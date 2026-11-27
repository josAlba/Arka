/** Whether a server can open a terminal, as the buttons show it (SDD §14.11). Pure. */
import type { TerminalTargetDto, TerminalUnavailable } from '@/lib/contracts-terminal';

export type Availability =
  | { state: 'loading' }
  | { state: 'available'; kind: 'ssh' | 'local' }
  | { state: 'unavailable'; reason: TerminalUnavailable };

/** The availability of `serverId` among the targets (`undefined`: still loading). */
export function availabilityOf(targets: readonly TerminalTargetDto[] | undefined, serverId: string): Availability {
  if (!targets) return { state: 'loading' };
  const target = targets.find((t) => t.serverId === serverId);
  if (!target) return { state: 'unavailable', reason: 'noShell' };
  if (target.kind) return { state: 'available', kind: target.kind };
  return { state: 'unavailable', reason: target.unavailable ?? 'noShell' };
}

/** The i18n key (namespace `terminal`) of the reason a button is disabled. */
export function reasonKey(availability: Availability): `unavailable.${TerminalUnavailable | 'loading'}` | null {
  switch (availability.state) {
    case 'loading':
      return 'unavailable.loading';
    case 'unavailable':
      return `unavailable.${availability.reason}`;
    default:
      return null;
  }
}
