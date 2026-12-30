/**
 * Hooks of the destinations (SDD §9.2, §9.3 Storage) over the `Backend` port:
 * queries under `['destinations']` / `['destination', id]` / `['volumes']` (refetched by
 * `readmodel://invalidated`), commands as mutations, and the live deliveries of the
 * synchronizer (`destination://progress`) in zustand.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';
import { create } from 'zustand';
import { isAppVisible, subscribeAppVisibility } from './visibility';
import type {
  Credential,
  RecoverySourceInput,
  DeliveryProgressDto,
  DestinationDraft,
  DestinationKindDto,
  DestinationLocationDraft,
  DestinationQuotaDto,
  SchematicVolume,
  TransferProgressDto,
  TransferRequest,
} from './contracts-destinations';
import { getBackend } from './ipc';
import { schematicVolumeKey, selectSchematicVolumes } from './volume-select';

export const destinationKeys = {
  all: ['destinations'] as const,
  list: ['destinations', 'list'] as const,
  detail: (id: string) => ['destination', id] as const,
  volumes: ['volumes'] as const,
  browse: (key: string, path: string) => ['destinationBrowse', key, path] as const,
  locate: (path: string) => ['locateVolume', path] as const,
  transfers: ['transfers'] as const,
  openTransfers: ['transfers', 'open'] as const,
  transfer: (id: string) => ['transfers', 'one', id] as const,
  transferPreview: (key: string) => ['transfers', 'preview', key] as const,
  quotaPreview: (id: string, key: string) => ['destination', id, 'quotaPreview', key] as const,
  advice: (planId: string, size: number) => ['destinations', 'advice', planId, size] as const,
  recoverySources: ['recoverySources'] as const,
  recoverySnapshot: (id: string) => ['recoverySnapshot', id] as const,
  /** Own key: only a write, a deletion, a compaction, a transfer or an encryption change
   * invalidates it (not every `destinations` event). */
  dedup: (id: string) => ['dedupRepository', id] as const,
};

export function useDestinations() {
  return useQuery({ queryKey: destinationKeys.list, queryFn: () => getBackend().listDestinations(), staleTime: Infinity });
}

export function useDestinationDetail(id: string | null) {
  return useQuery({
    queryKey: destinationKeys.detail(id ?? ''),
    queryFn: () => getBackend().getDestinationDetail(id ?? ''),
    enabled: id !== null,
    staleTime: Infinity,
  });
}

/** The mounted volumes (live: refetched every few seconds while the app is visible). */
export function useVolumes(refetchMs = 5_000) {
  return useQuery({
    queryKey: destinationKeys.volumes,
    queryFn: () => getBackend().detectVolumes(),
    staleTime: 2_000,
    // Constant: react-query skips the tick while the app is hidden (`setAppVisible` drives
    // `focusManager`) and resumes on its own when it is shown again.
    refetchInterval: refetchMs,
  });
}

/**
 * The volumes as the schematic graph needs them, with a stable reference while its structure
 * (mounts, their kind and destination) does not change. The 5-second refetch still updates
 * `freeBytes` for the ghost node, but never rebuilds the graph because of it.
 */
export function useSchematicVolumes() {
  const cache = useRef<{ key: string; value: SchematicVolume[] } | null>(null);
  return useQuery({
    queryKey: destinationKeys.volumes,
    queryFn: () => getBackend().detectVolumes(),
    staleTime: 2_000,
    refetchInterval: 5_000,
    select: (volumes) => {
      const next = selectSchematicVolumes(volumes);
      const key = schematicVolumeKey(next);
      if (cache.current?.key === key) return cache.current.value;
      cache.current = { key, value: next };
      return next;
    },
  });
}

/** Live free space of one volume (the ghost node), without rebuilding the graph. */
export function useVolumeFreeBytes(uuid: string | undefined) {
  return useQuery({
    queryKey: destinationKeys.volumes,
    queryFn: () => getBackend().detectVolumes(),
    enabled: uuid !== undefined,
    staleTime: 2_000,
    refetchInterval: 5_000,
    select: (volumes) => (uuid === undefined ? undefined : volumes.find((v) => v.uuid === uuid)?.freeBytes),
  });
}

export function useBrowseDestination(target: { destinationId: string } | { draft: DestinationDraft } | null, path: string) {
  const key = target === null ? '' : JSON.stringify(target);
  return useQuery({
    queryKey: destinationKeys.browse(key, path),
    queryFn: () => getBackend().browseDestination(target ?? { destinationId: '' }, path),
    enabled: target !== null,
    retry: false,
    staleTime: 30_000,
  });
}

/** Is the folder `path` on a removable volume (task wizard, SDD §6.3.1)? */
export function useLocateVolume(path: string | null) {
  return useQuery({
    queryKey: destinationKeys.locate(path ?? ''),
    queryFn: () => getBackend().locateVolume(path ?? ''),
    enabled: path !== null && path.startsWith('/'),
    staleTime: 10_000,
    retry: false,
  });
}

function useInvalidateDestinations() {
  const queryClient = useQueryClient();
  return () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: destinationKeys.all }),
      queryClient.invalidateQueries({ queryKey: ['destination'] }),
      queryClient.invalidateQueries({ queryKey: destinationKeys.volumes }),
      queryClient.invalidateQueries({ queryKey: ['schematic'] }),
    ]);
}

export function useAddDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: ({ name, draft }: { name: string; draft: DestinationDraft }) => getBackend().addDestination(name, draft),
    onSettled: invalidate,
  });
}

export function useUpdateDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: ({ id, name, kind, location }: { id: string; name: string; kind: DestinationKindDto; location?: DestinationLocationDraft }) =>
      getBackend().updateDestination(id, name, kind, location),
    onSettled: invalidate,
  });
}

export function useRemoveDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id: string) => getBackend().removeDestination(id), onSettled: invalidate });
}

export function useTestDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (target: ({ destinationId: string } | { draft: DestinationDraft }) & { measure?: boolean }) =>
      getBackend().testDestination('destinationId' in target ? { destinationId: target.destinationId } : { draft: target.draft }, target.measure),
    onSettled: (_data, _error, target) => ('destinationId' in target ? invalidate() : undefined),
  });
}

export function useMoveDestinationRoot() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: ({ id, root }: { id: string; root: string }) => getBackend().moveDestinationRoot(id, root),
    onSettled: invalidate,
  });
}

export function useEjectDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id: string) => getBackend().ejectDestination(id), onSettled: invalidate });
}

export function useEjectVolume() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (target: { planId: string } | { volumeUuid: string }) => getBackend().ejectVolume(target),
    onSettled: invalidate,
  });
}

export function useTrustDestinationHostKey() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: ({ id, fingerprint }: { id: string; fingerprint: string }) => getBackend().trustDestinationHostKey(id, fingerprint),
    onSettled: invalidate,
  });
}

// --- Transfers between destinations (SDD §6.11.2) -----------------------------------------

/** The summary of the transfer wizard (refetched while its inputs change). */
export function useTransferPreview(request: Omit<TransferRequest, 'retargetPlans' | 'removeSource'> | null) {
  const key = request === null ? '' : JSON.stringify(request);
  return useQuery({
    queryKey: destinationKeys.transferPreview(key),
    queryFn: () => getBackend().previewDestinationTransfer(request ?? { fromId: '', toId: '', mode: 'move' }),
    enabled: request !== null && request.toId !== '',
    retry: false,
    staleTime: 5_000,
  });
}

/** The transfers queued, running or paused (the dock and the panel of a destination). */
export function useOpenTransfers() {
  return useQuery({
    queryKey: destinationKeys.openTransfers,
    queryFn: () => getBackend().listDestinationTransfers(true),
    staleTime: 10_000,
  });
}

export function useTransfer(id: string | null) {
  return useQuery({
    queryKey: destinationKeys.transfer(id ?? ''),
    queryFn: () => getBackend().getDestinationTransfer(id ?? ''),
    enabled: id !== null,
    staleTime: 2_000,
  });
}

function useInvalidateTransfers() {
  const queryClient = useQueryClient();
  const destinations = useInvalidateDestinations();
  return () => Promise.all([queryClient.invalidateQueries({ queryKey: destinationKeys.transfers }), destinations()]);
}

export function useTransferDestination() {
  const invalidate = useInvalidateTransfers();
  return useMutation({ mutationFn: (request: TransferRequest) => getBackend().transferDestination(request), onSettled: invalidate });
}

export function useResumeTransfer() {
  const invalidate = useInvalidateTransfers();
  return useMutation({ mutationFn: (id: string) => getBackend().resumeDestinationTransfer(id), onSettled: invalidate });
}

export function useCancelTransfer() {
  const invalidate = useInvalidateTransfers();
  return useMutation({ mutationFn: (id: string) => getBackend().cancelDestinationTransfer(id), onSettled: invalidate });
}

// --- Maximum space (SDD §6.11.3) -------------------------------------------------------------

/** The editor of the maximum space: what it would free or block (debounced by the caller). */
export function useQuotaPreview(destinationId: string | null, quota: DestinationQuotaDto | null) {
  const key = quota === null ? '' : JSON.stringify(quota);
  return useQuery({
    queryKey: destinationKeys.quotaPreview(destinationId ?? '', key),
    queryFn: () => getBackend().previewDestinationQuota(destinationId ?? '', quota ?? { maxBytes: 0, whenFull: 'freeOldest', warnAtPercent: 90 }),
    enabled: destinationId !== null && quota !== null,
    retry: false,
    staleTime: 5_000,
    placeholderData: (previous) => previous,
  });
}

export function useSetDestinationQuota() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: ({ id, quota }: { id: string; quota?: DestinationQuotaDto }) => getBackend().setDestinationQuota(id, quota),
    onSettled: invalidate,
  });
}

/** `ExportVersionAsZip` ("Exportar como zip"): an incremental version as a plain zip. */
export function useExportVersionAsZip() {
  return useMutation({
    mutationFn: ({ versionId, folder }: { versionId: string; folder: string }) => getBackend().exportVersionAsZip(versionId, folder),
  });
}

/**
 * The deduplicated repository of a destination (physical against logical space, what a
 * compaction would free). It lists the destination, so only for a connected one, and kept a
 * while: its own `['dedupRepository', id]` key is invalidated only when the repository
 * changes (a new copy, a deletion, a compaction, a transfer or encryption).
 */
export function useDedupRepository(destinationId: string | null, enabled = true) {
  return useQuery({
    queryKey: destinationKeys.dedup(destinationId ?? ''),
    queryFn: () => getBackend().getDedupRepository(destinationId ?? ''),
    enabled: destinationId !== null && enabled,
    staleTime: 60_000,
    retry: false,
  });
}

/** `CompactRepository` ("Compactar ahora"): the summary arrives in the activity. */
export function useCompactRepository() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id: string) => getBackend().compactRepository(id), onSettled: invalidate });
}

/** `RepairRepository` ("Reparar"): the chunks of the damaged packs, from other destinations. */
export function useRepairRepository() {
  const invalidate = useInvalidateDestinations();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => getBackend().repairRepository(id),
    onSettled: async () => {
      await invalidate();
      await client.invalidateQueries({ queryKey: ['versions'] });
    },
  });
}

/** `RepairVersion` ("Reparar" a version, SDD §10.8). */
export function useRepairVersion() {
  const invalidate = useInvalidateDestinations();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (versionId: string) => getBackend().repairVersion(versionId),
    onSettled: async () => {
      await invalidate();
      await Promise.all([client.invalidateQueries({ queryKey: ['versions'] }), client.invalidateQueries({ queryKey: ['plan'] })]);
    },
  });
}

export function useDeliverPendingCopies() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id?: string) => getBackend().deliverPendingCopies(id), onSettled: invalidate });
}

// --- Live deliveries (`destination://progress`) and transfers (`transfer://progress`) -----

interface DeliveryLive {
  /** The delivery in flight of each destination. */
  byDestination: Record<string, DeliveryProgressDto>;
  /** The transfers in flight, by id. */
  transfers: Record<string, TransferProgressDto>;
  /** Destinations that are the source of a transfer in flight: their particles go to the Mac. */
  sources: Record<string, true>;
  apply: (progress: DeliveryProgressDto[]) => void;
  applyTransfers: (progress: TransferProgressDto[]) => void;
}

export const useDeliveryLive = create<DeliveryLive>((set) => ({
  byDestination: {},
  transfers: {},
  sources: {},
  apply: (progress) => set({ byDestination: Object.fromEntries(progress.map((p) => [p.destinationId, p])) }),
  applyTransfers: (progress) =>
    set({
      transfers: Object.fromEntries(progress.map((p) => [p.transferId, p])),
      sources: Object.fromEntries(progress.map((p) => [p.fromId, true as const])),
    }),
}));

/** Feeds `useDeliveryLive` (mounted once, at the root). */
export function useDestinationEvents(): void {
  const queryClient = useQueryClient();
  // Hidden: keep the latest sample and apply it on show (no background re-renders).
  const hiddenDelivery = useRef<DeliveryProgressDto[] | null>(null);
  useEffect(
    () =>
      getBackend().onDestinationProgress((progress) => {
        if (isAppVisible()) useDeliveryLive.getState().apply(progress);
        else hiddenDelivery.current = progress;
      }),
    [],
  );
  useEffect(() => {
    let hiddenTransfers: TransferProgressDto[] | null = null;
    const off = getBackend().onTransferProgress((progress) => {
      if (!isAppVisible()) {
        hiddenTransfers = progress;
        return;
      }
      const before = Object.keys(useDeliveryLive.getState().transfers).length;
      useDeliveryLive.getState().applyTransfers(progress);
      // One ended: the dock and the panels read its final state.
      if (progress.length < before) void queryClient.invalidateQueries({ queryKey: destinationKeys.transfers });
    });
    const offVisibility = subscribeAppVisibility((visible) => {
      if (!visible) return;
      if (hiddenDelivery.current) {
        useDeliveryLive.getState().apply(hiddenDelivery.current);
        hiddenDelivery.current = null;
      }
      if (hiddenTransfers) {
        useDeliveryLive.getState().applyTransfers(hiddenTransfers);
        hiddenTransfers = null;
        void queryClient.invalidateQueries({ queryKey: destinationKeys.transfers });
      }
    });
    return () => {
      off();
      offVisibility();
    };
  }, [queryClient]);
}

// --- Encryption (SDD §16.1) ----------------------------------------------------------------

/** A new recovery sheet (24 words); not cached: every activation or rotation gets its own. */
export function useRecoverySheet(enabled: boolean) {
  return useQuery({
    queryKey: ['recoverySheet'],
    queryFn: () => getBackend().prepareDestinationEncryption(),
    enabled,
    staleTime: Infinity,
    gcTime: 0,
  });
}

export function useEnableEncryption() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (a: { id: string; password: string; recoveryKey: string; remember: boolean; previousPassword?: string }) =>
      getBackend().enableDestinationEncryption(a.id, a.password, a.recoveryKey, a.remember, a.previousPassword),
    onSettled: invalidate,
  });
}

export function useChangeEncryptionPassword() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (a: { id: string; current: Credential; newPassword: string; remember: boolean }) =>
      getBackend().changeDestinationPassword(a.id, a.current, a.newPassword, a.remember),
    onSettled: invalidate,
  });
}

export function useRotateEncryptionKey() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (a: { id: string; password: string; recoveryKey: string }) => getBackend().rotateDestinationKey(a.id, a.password, a.recoveryKey),
    onSettled: invalidate,
  });
}

export function useDisableEncryption() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id: string) => getBackend().disableDestinationEncryption(id), onSettled: invalidate });
}

export function useUnlockDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (a: { id: string; credential: Credential; remember: boolean }) => getBackend().unlockDestination(a.id, a.credential, a.remember),
    onSettled: invalidate,
  });
}

export function useLockDestination() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id: string) => getBackend().lockDestination(id), onSettled: invalidate });
}

// --- Speed (SDD §6.11.1) -------------------------------------------------------------------

/** Estimates and recommendation of the *Destinos* step (refetched with the destinations). */
export function useDestinationAdvice(planId: string | undefined, sizeBytes: number | undefined, enabled = true) {
  return useQuery({
    queryKey: destinationKeys.advice(planId ?? '', sizeBytes ?? 0),
    queryFn: () => getBackend().getDestinationAdvice(planId, sizeBytes),
    enabled,
    staleTime: 30_000,
  });
}

// --- Recovery from the copies (SDD §16.2) --------------------------------------------------

export function useRecoverySources(enabled: boolean) {
  return useQuery({ queryKey: destinationKeys.recoverySources, queryFn: () => getBackend().detectRecoverySources(), enabled, staleTime: 0 });
}

export function useOpenRecoverySource() {
  const invalidate = useInvalidateDestinations();
  return useMutation({
    mutationFn: (a: { source: RecoverySourceInput; credential?: Credential; remember: boolean }) =>
      getBackend().openRecoverySource(a.source, a.credential, a.remember),
    onSettled: invalidate,
  });
}

export function useRecoverySnapshot(id: string | null) {
  return useQuery({
    queryKey: destinationKeys.recoverySnapshot(id ?? ''),
    queryFn: () => getBackend().getRecoverySnapshot(id ?? ''),
    enabled: id !== null,
    retry: false,
    staleTime: Infinity,
  });
}
