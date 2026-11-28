/** Whether the Git tab shows in the top bar: some server has an access that can hold repositories (SFTP, FTP or local). */
import { useServers } from '@/lib/ipc';
import { REPO_ACCESSES } from './model/table';

export function useGitVisible(): boolean {
  const { data } = useServers();
  return (data ?? []).some((s) => s.accesses.some((a) => REPO_ACCESSES.includes(a)));
}
