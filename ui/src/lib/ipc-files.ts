/**
 * Hooks of the server file explorer (SDD §14.12) over the `Backend` port (`lib/ipc.ts`):
 * queries are react-query hooks, commands are mutations, and `files://transfers` feeds a
 * small zustand store (ephemeral live state). A finished upload or deletion refetches the
 * folders it touched.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import { create } from 'zustand';
import type {
  EnqueueDownloadRequestDto,
  EnqueueUploadRequestDto,
  FileAccessKind,
  FileRefDto,
  SaveTextFileRequestDto,
  TransferDto,
} from './contracts-files';
import { getBackend } from './ipc';

export const filesKeys = {
  explorer: (serverId: string) => ['files', 'explorer', serverId] as const,
  list: (serverId: string, access: FileAccessKind, path: string) => ['files', 'list', serverId, access, path] as const,
  listOf: (serverId: string) => ['files', 'list', serverId] as const,
  text: (serverId: string, path: string) => ['files', 'text', serverId, path] as const,
  versions: (serverId: string, path: string) => ['files', 'versions', serverId, path] as const,
  versionText: (versionId: string, path: string) => ['files', 'versionText', versionId, path] as const,
  deletePreview: (serverId: string, paths: readonly string[]) => ['files', 'deletePreview', serverId, ...paths] as const,
};

// --- The queue ---------------------------------------------------------------------------------

interface TransfersLive {
  transfers: TransferDto[];
  set(transfers: TransferDto[]): void;
}

export const useTransfersLive = create<TransfersLive>((set) => ({
  transfers: [],
  set: (transfers) => set({ transfers }),
}));

const FINISHED = new Set<TransferDto['state']>(['succeeded', 'failed', 'cancelled']);

/** Subscribes to `files://transfers` (mount once, in the explorer host). */
export function useTransferEvents(): void {
  const queryClient = useQueryClient();
  useEffect(() => {
    let seen = new Map<string, TransferDto['state']>();
    const apply = (transfers: TransferDto[]) => {
      useTransfersLive.getState().set(transfers);
      const next = new Map<string, TransferDto['state']>();
      for (const t of transfers) {
        next.set(t.id, t.state);
        // A job that just finished changed a folder of its server (or the activity log).
        if (FINISHED.has(t.state) && seen.get(t.id) !== t.state && t.kind !== 'download') {
          void queryClient.invalidateQueries({ queryKey: filesKeys.listOf(t.serverId) });
          void queryClient.invalidateQueries({ queryKey: ['activity'] });
        }
      }
      seen = next;
    };
    void getBackend()
      .listTransfers()
      .then(apply)
      .catch(() => undefined);
    return getBackend().onTransfers(apply);
  }, [queryClient]);
}

// --- Queries -----------------------------------------------------------------------------------

export function useFileExplorer(serverId: string | null) {
  return useQuery({
    queryKey: filesKeys.explorer(serverId ?? ''),
    queryFn: () => getBackend().getFileExplorer(serverId ?? ''),
    enabled: serverId !== null,
    staleTime: 30_000,
    retry: false,
  });
}

export function useRemoteDir(ref: FileRefDto | null) {
  return useQuery({
    queryKey: filesKeys.list(ref?.serverId ?? '', ref?.access ?? 'sftp', ref?.path ?? ''),
    queryFn: () => getBackend().listRemoteDir(ref ?? { serverId: '', access: 'sftp', path: '/' }),
    enabled: ref !== null,
    staleTime: 10_000,
    retry: false,
  });
}

export function useTextFile(ref: FileRefDto | null) {
  return useQuery({
    queryKey: filesKeys.text(ref?.serverId ?? '', ref?.path ?? ''),
    queryFn: () => getBackend().openTextFile(ref ?? { serverId: '', access: 'sftp', path: '/' }),
    enabled: ref !== null,
    // The editor owns the text once it is open: never refetched behind its back.
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });
}

export function useDeletePreview(req: { serverId: string; access: FileAccessKind; paths: string[] } | null) {
  return useQuery({
    queryKey: filesKeys.deletePreview(req?.serverId ?? '', req?.paths ?? []),
    queryFn: () => getBackend().previewDelete(req ?? { serverId: '', access: 'sftp', paths: [] }),
    enabled: req !== null && req.paths.length > 0,
    staleTime: 0,
    retry: false,
  });
}

export function useFileVersions(req: { serverId: string; path: string } | null) {
  return useQuery({
    queryKey: filesKeys.versions(req?.serverId ?? '', req?.path ?? ''),
    queryFn: () => getBackend().getFileVersions(req ?? { serverId: '', path: '/' }),
    enabled: req !== null,
    staleTime: 30_000,
    retry: false,
  });
}

export function useVersionText(req: { versionId: string; path: string } | null) {
  return useQuery({
    queryKey: filesKeys.versionText(req?.versionId ?? '', req?.path ?? ''),
    queryFn: () => getBackend().readVersionFile(req ?? { versionId: '', path: '/' }),
    enabled: req !== null,
    staleTime: Infinity,
    retry: false,
  });
}

// --- Commands ----------------------------------------------------------------------------------

function useRefreshDir() {
  const queryClient = useQueryClient();
  return (serverId: string) => {
    void queryClient.invalidateQueries({ queryKey: filesKeys.listOf(serverId) });
    void queryClient.invalidateQueries({ queryKey: ['activity'] });
  };
}

export function useCreateRemoteFolder() {
  const refresh = useRefreshDir();
  return useMutation({
    mutationFn: (req: FileRefDto & { name: string }) => getBackend().createRemoteFolder(req),
    onSuccess: (_path, req) => refresh(req.serverId),
  });
}

export function useRenameRemotePath() {
  const refresh = useRefreshDir();
  return useMutation({
    mutationFn: (req: FileRefDto & { newName: string }) => getBackend().renameRemotePath(req),
    onSuccess: (_path, req) => refresh(req.serverId),
  });
}

export function useDeleteRemotePaths() {
  return useMutation({
    mutationFn: (req: { serverId: string; access: FileAccessKind; paths: string[] }) => getBackend().deleteRemotePaths(req),
  });
}

export function useSaveTextFile() {
  const refresh = useRefreshDir();
  return useMutation({
    mutationFn: (req: SaveTextFileRequestDto) => getBackend().saveTextFile(req),
    onSuccess: (outcome, req) => {
      if (outcome.outcome === 'saved') refresh(req.serverId);
    },
  });
}

export function useUpload() {
  return useMutation({
    mutationFn: async ({ request }: { request: EnqueueUploadRequestDto }) => getBackend().enqueueUpload(request),
  });
}

export function useDownload() {
  return useMutation({
    mutationFn: async (req: Omit<EnqueueDownloadRequestDto, 'localDir'>) => {
      const localDir = await getBackend().pickDownloadFolder();
      if (!localDir) return [];
      return getBackend().enqueueDownload({ ...req, localDir });
    },
  });
}

export function useTransferActions() {
  return {
    cancel: (id: string) => getBackend().cancelTransfer(id),
    retry: (id: string) => getBackend().retryTransfer(id),
    clear: () => getBackend().clearTransfers(),
  };
}
