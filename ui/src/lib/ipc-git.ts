/**
 * Hooks of the Git view (SDD §14.10) over the `Backend` port (`lib/ipc.ts`): queries are
 * react-query hooks under `['git', …]` (refetched by `readmodel://invalidated` after every
 * Git event), commands are mutations. The graph is an infinite query of pages of 200.
 */
import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type { AccessKind } from './contracts';
import type { GitOperationDto } from './contracts-git';
import { getBackend } from './ipc';

export const GRAPH_PAGE = 200;

export const gitKeys = {
  all: ['git'] as const,
  repositories: (serverId?: string) => ['git', 'repositories', serverId ?? 'all'] as const,
  status: (repoId: string) => ['git', 'status', repoId] as const,
  graph: (repoId: string) => ['git', 'graph', repoId] as const,
  commit: (repoId: string, commit: string) => ['git', 'commit', repoId, commit] as const,
  preview: (repoId: string, operation: GitOperationDto) => ['git', 'preview', repoId, operation] as const,
};

/** The repositories of a server (or of all) and the capabilities of their accesses. */
export function useGitRepositories(serverId?: string) {
  return useQuery({ queryKey: gitKeys.repositories(serverId), queryFn: () => getBackend().listGitRepositories(serverId) });
}

/** The live state of a repository (a connection to the server). */
export function useGitStatus(repoId: string | null) {
  return useQuery({
    queryKey: gitKeys.status(repoId ?? ''),
    queryFn: () => getBackend().getGitStatus(repoId ?? ''),
    enabled: repoId !== null,
    staleTime: 15_000,
    retry: false,
  });
}

/** The commit graph, page by page (children before parents). */
export function useGitGraph(repoId: string | null) {
  return useInfiniteQuery({
    queryKey: gitKeys.graph(repoId ?? ''),
    queryFn: ({ pageParam }) => getBackend().getGitGraph(repoId ?? '', pageParam, GRAPH_PAGE),
    initialPageParam: 0,
    getNextPageParam: (last) => (last.hasMore ? last.skip + last.commits.length : undefined),
    enabled: repoId !== null,
    staleTime: 15_000,
    retry: false,
  });
}

export function useGitCommit(repoId: string | null, commit: string | null) {
  return useQuery({
    queryKey: gitKeys.commit(repoId ?? '', commit ?? ''),
    queryFn: () => getBackend().getGitCommit(repoId ?? '', commit ?? ''),
    enabled: repoId !== null && commit !== null,
    staleTime: Infinity,
    retry: false,
  });
}

/** What an operation would change (asked when its dialog opens; never cached for long). */
export function useGitPreview(repoId: string, operation: GitOperationDto | null) {
  return useQuery({
    queryKey: operation ? gitKeys.preview(repoId, operation) : ['git', 'preview', repoId, 'none'],
    queryFn: () => getBackend().previewGitOperation(repoId, operation ?? { kind: 'fetch' }),
    enabled: operation !== null,
    staleTime: 0,
    gcTime: 0,
    retry: false,
  });
}

function useInvalidateGit() {
  const queryClient = useQueryClient();
  return () => {
    void queryClient.invalidateQueries({ queryKey: gitKeys.all });
    void queryClient.invalidateQueries({ queryKey: ['activity'] });
  };
}

export function useDetectGitRepositories() {
  const invalidate = useInvalidateGit();
  return useMutation({ mutationFn: (serverId: string) => getBackend().detectGitRepositories(serverId), onSettled: invalidate });
}

export function useAddGitRepository() {
  const invalidate = useInvalidateGit();
  return useMutation({
    mutationFn: ({ serverId, path, access }: { serverId: string; path: string; access?: AccessKind }) => getBackend().addGitRepository(serverId, path, access),
    onSettled: invalidate,
  });
}

export function useRemoveGitRepository() {
  const invalidate = useInvalidateGit();
  return useMutation({ mutationFn: (repoId: string) => getBackend().removeGitRepository(repoId), onSettled: invalidate });
}

export function useProbeExecCapability() {
  const invalidate = useInvalidateGit();
  return useMutation({
    mutationFn: ({ serverId, access }: { serverId: string; access: AccessKind }) => getBackend().probeExecCapability(serverId, access),
    onSettled: invalidate,
  });
}

export function useRunGitOperation() {
  const invalidate = useInvalidateGit();
  return useMutation({
    mutationFn: ({ repoId, operation, confirmation, safetyBackup }: { repoId: string; operation: GitOperationDto; confirmation?: string; safetyBackup: boolean }) =>
      getBackend().runGitOperation(repoId, operation, confirmation, safetyBackup),
    onSettled: invalidate,
  });
}
