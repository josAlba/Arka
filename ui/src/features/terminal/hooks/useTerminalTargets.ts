/** `ListTerminalTargets` (react-query): refetched with the servers (same key prefix). */
import { useQuery } from '@tanstack/react-query';
import { getBackend } from '@/lib/ipc';
import { availabilityOf, type Availability } from '../model/availability';

export const terminalKeys = {
  /** Under `['servers']`: an access added or a host key trusted refetches it. */
  targets: ['servers', 'terminalTargets'] as const,
};

export function useTerminalTargets() {
  return useQuery({
    queryKey: terminalKeys.targets,
    queryFn: () => getBackend().listTerminalTargets(),
    staleTime: 30_000,
  });
}

export function useTerminalAvailability(serverId: string): Availability {
  const { data } = useTerminalTargets();
  return availabilityOf(data, serverId);
}
