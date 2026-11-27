/** The chips of the notification centre (kind and severity: several; server and group: one). */
import type { AlertKind, Severity } from '@/lib/contracts-alerts';

export interface AlertChipFilters {
  kinds: AlertKind[];
  severities: Severity[];
  serverId: string | null;
  groupId: string | null;
}

export const EMPTY_ALERT_FILTERS: AlertChipFilters = { kinds: [], severities: [], serverId: null, groupId: null };

/** What the panel shows for an error of "Comprobar ahora". */
export function checkErrorKey(code: string): 'space.busy' | 'space.offline' | 'space.off' | null {
  if (code === 'server_busy') return 'space.busy';
  if (code === 'server_offline') return 'space.offline';
  if (code === 'invalid_input' || code === 'validation') return 'space.off';
  return null;
}
