/**
 * Public API of the Git view (SDD §14.10) for other features: the server panel (section
 * "Repositorios"), the file explorer (the places of the sidebar) and ⌘K.
 */
import type { FilePlaceDto } from '@/lib/contracts-files';
import { useGitRepositories } from '@/lib/ipc-git';
import { useGitUi } from './store';


/** Opens the Git view of a repository. */
export function openGitRepository(repoId: string): void {
  useGitUi.getState().open(repoId);
}

/** The known repositories of a server as places of the file explorer ("Repositorios"). */
export function useRepositoryPlaces(serverId: string): FilePlaceDto[] {
  const { data } = useGitRepositories(serverId);
  return (data?.repositories ?? []).map((r) => ({ kind: 'repository', label: r.name, path: r.path }));
}
