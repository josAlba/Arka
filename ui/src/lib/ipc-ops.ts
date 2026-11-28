/**
 * Hooks of the operations (SDD §10.8: notifications, verification, RebuildCatalog and
 * the configuration XML), over the same `Backend` port as `./ipc`.
 */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import type { ExportConfigRequestDto, ImportRequestDto } from './contracts-ops';
import { getBackend, queryKeys } from './ipc';

export const opsKeys = {
  rebuildPreview: ['rebuildPreview'] as const,
};

/** Every read model a configuration import or a rebuild can change. */
function invalidateAll(queryClient: QueryClient): Promise<unknown> {
  const keys = [
    queryKeys.schematic,
    queryKeys.plans,
    queryKeys.servers,
    queryKeys.serverGroups,
    queryKeys.settings,
    queryKeys.diagnostics,
    ['versions'],
    ['activity'],
    ['plan'],
    opsKeys.rebuildPreview,
  ];
  return Promise.all(keys.map((queryKey) => queryClient.invalidateQueries({ queryKey })));
}

export function useSetWebhook() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (url: string | null) => getBackend().setWebhook(url),
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.settings }),
  });
}

export function useTestWebhook() {
  return useMutation({ mutationFn: (url: string | null) => getBackend().testWebhook(url) });
}

export function useVerifyVersion() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (versionId: string) => getBackend().verifyVersion(versionId),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: ['versions'] }),
        queryClient.invalidateQueries({ queryKey: queryKeys.schematic }),
        queryClient.invalidateQueries({ queryKey: ['plan'] }),
        queryClient.invalidateQueries({ queryKey: ['activity'] }),
      ]),
  });
}

export function useStartVerification() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => getBackend().startVerification(),
    onSettled: () => queryClient.invalidateQueries({ queryKey: queryKeys.settings }),
  });
}

/** What a rebuild would change (only while the dialog is open). */
export function useRebuildPreview(enabled: boolean) {
  return useQuery({
    queryKey: opsKeys.rebuildPreview,
    queryFn: () => getBackend().previewRebuildCatalog(),
    enabled,
    staleTime: 0,
    retry: false,
  });
}

export function useRebuildCatalog() {
  const queryClient = useQueryClient();
  return useMutation({ mutationFn: () => getBackend().rebuildCatalog(), onSettled: () => invalidateAll(queryClient) });
}

export function useExportConfig() {
  return useMutation({ mutationFn: (req: ExportConfigRequestDto) => getBackend().exportConfig(req) });
}

export function usePreviewImport() {
  return useMutation({ mutationFn: ({ xml, password }: { xml: string; password: string | null }) => getBackend().previewImport(xml, password) });
}

export function useImportConfig() {
  const queryClient = useQueryClient();
  return useMutation({ mutationFn: (req: ImportRequestDto) => getBackend().importConfig(req), onSettled: () => invalidateAll(queryClient) });
}
