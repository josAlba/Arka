/** Whether the Containers tab shows in the top bar: some server has a Docker access. */
import { useServers } from '@/lib/ipc';

export function useContainersVisible(): boolean {
  const { data } = useServers();
  return (data ?? []).some((s) => s.accesses.includes('docker'));
}
