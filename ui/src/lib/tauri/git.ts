/**
 * The Git view (SDD §14.10) over the generated `commands.*`. The DTOs of the backend have the
 * shapes of `contracts-git.ts`; absent optional fields come as `null` and are removed.
 */
import { commands } from '@/bindings';
import type { AccessKind } from '@/lib/contracts';
import type {
  ExecCapabilityDto,
  GitBackend,
  GitCommitDetailDto,
  GitDetectionDto,
  GitGraphDto,
  GitOperationResultDto,
  GitPreviewDto,
  GitRepositoriesDto,
  GitStatusDto,
} from '@/lib/contracts-git';
import { withoutNulls } from './containers';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriGit(): GitBackend {
  return {
    listGitRepositories: async (serverId): Promise<GitRepositoriesDto> =>
      withoutNulls(await call(commands.listGitRepositories(serverId ?? null))),
    detectGitRepositories: async (serverId): Promise<GitDetectionDto> => withoutNulls(await call(commands.detectGitRepositories(serverId))),
    addGitRepository: (serverId, path, access?: AccessKind) => call(commands.addGitRepository(serverId, path.trim(), access ?? null)),
    removeGitRepository: async (repoId) => {
      await call(commands.removeGitRepository(repoId));
    },
    probeExecCapability: async (serverId, access): Promise<ExecCapabilityDto> =>
      withoutNulls(await call(commands.probeExecCapability(serverId, access))),
    getGitStatus: async (repoId): Promise<GitStatusDto> => withoutNulls(await call(commands.getGitStatus(repoId))),
    getGitGraph: async (repoId, skip, limit): Promise<GitGraphDto> =>
      withoutNulls(await call(commands.getGitGraph(repoId, skip ?? null, limit ?? null))),
    getGitCommit: async (repoId, commit): Promise<GitCommitDetailDto> => withoutNulls(await call(commands.getGitCommit(repoId, commit))),
    previewGitOperation: async (repoId, operation): Promise<GitPreviewDto> =>
      withoutNulls(await call(commands.previewGitOperation(repoId, operation))),
    runGitOperation: async (repoId, operation, confirmation, safetyBackup): Promise<GitOperationResultDto> =>
      withoutNulls(await call(commands.runGitOperation(repoId, operation, confirmation ?? null, safetyBackup))),
  };
}
