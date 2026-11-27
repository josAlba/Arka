/**
 * Hooks of the destinations (2B-dest, SDD §9.2, §9.3 Storage) over the `Backend` port:
 * queries under `['destinations']` / `['destination', id]` / `['volumes']` (refetched by
 * `readmodel://invalidated`), commands as mutations, and the live deliveries of the
 * synchronizer (`destination://progress`) in zustand.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { create } from 'zustand';
import type { DeliveryProgressDto, DestinationDraft, DestinationKindDto, DestinationLocationDraft } from './contracts-destinations';
import { getBackend } from './ipc';

export const destinationKeys = {
  all: ['destinations'] as const,
  list: ['destinations', 'list'] as const,
  detail: (id: string) => ['destination', id] as const,
  volumes: ['volumes'] as const,
  browse: (key: string, path: string) => ['destinationBrowse', key, path] as const,
  locate: (path: string) => ['locateVolume', path] as const,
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

/** The mounted volumes (live: refetched every few seconds while it is shown). */
export function useVolumes(refetchMs = 5_000) {
  return useQuery({ queryKey: destinationKeys.volumes, queryFn: () => getBackend().detectVolumes(), staleTime: 2_000, refetchInterval: refetchMs });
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
    mutationFn: (target: { destinationId: string } | { draft: DestinationDraft }) => getBackend().testDestination(target),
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

export function useDeliverPendingCopies() {
  const invalidate = useInvalidateDestinations();
  return useMutation({ mutationFn: (id?: string) => getBackend().deliverPendingCopies(id), onSettled: invalidate });
}

// --- Live deliveries (`destination://progress`) ------------------------------------------

interface DeliveryLive {
  /** The delivery in flight of each destination. */
  byDestination: Record<string, DeliveryProgressDto>;
  apply: (progress: DeliveryProgressDto[]) => void;
}

export const useDeliveryLive = create<DeliveryLive>((set) => ({
  byDestination: {},
  apply: (progress) => set({ byDestination: Object.fromEntries(progress.map((p) => [p.destinationId, p])) }),
}));

/** Feeds `useDeliveryLive` (mounted once, at the root). */
export function useDestinationEvents(): void {
  useEffect(() => getBackend().onDestinationProgress((progress) => useDeliveryLive.getState().apply(progress)), []);
}
