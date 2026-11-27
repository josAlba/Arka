/**
 * The sentence at the top of the quick panel (SDD §14.15), with the same priority as the
 * tray icon (`app/src/tray/state.rs`): copying > failed > alerts > paused > idle. Never colour
 * alone: every tone comes with an icon and the text.
 */
import type { TrayStatusDto } from '@/lib/contracts-tray';

export type HeadlineTone = 'busy' | 'err' | 'warn' | 'paused' | 'ok' | 'idle';

export type Headline =
  | { tone: 'busy'; key: 'copyingOne'; name: string }
  | { tone: 'busy'; key: 'copying'; busy: number; total: number }
  | { tone: 'busy'; key: 'restoring'; servers: string }
  | { tone: 'busy'; key: 'restoringMany'; count: number }
  | { tone: 'err'; key: 'failed'; count: number }
  | { tone: 'err' | 'warn'; key: 'alerts'; count: number }
  | { tone: 'paused'; key: 'paused' }
  | { tone: 'idle'; key: 'noTasks' }
  | { tone: 'ok'; key: 'allGood'; count: number };

/** `liveRuns`: runs in the last `run://progress` sample (ahead of the read model). */
export function headline(s: TrayStatusDto, liveRuns = 0): Headline {
  const runs = Math.max(s.runs.length, liveRuns);
  if (runs > 0) {
    const [only] = s.runs;
    if (runs === 1 && only && s.restores.length === 0) return { tone: 'busy', key: 'copyingOne', name: only.planName };
    return { tone: 'busy', key: 'copying', busy: runs + s.restores.length, total: Math.max(s.plans.total, runs) };
  }
  if (s.restores.length > 0) {
    const [one] = s.restores;
    if (s.restores.length === 1 && one && one.serverNames.length > 0) return { tone: 'busy', key: 'restoring', servers: one.serverNames.join(', ') };
    return { tone: 'busy', key: 'restoringMany', count: s.restores.length };
  }
  if (s.plans.failed > 0) return { tone: 'err', key: 'failed', count: s.plans.failed };
  if (s.alerts.open > 0) return { tone: s.alerts.openCritical > 0 ? 'err' : 'warn', key: 'alerts', count: s.alerts.open };
  if (s.pause) return { tone: 'paused', key: 'paused' };
  if (s.plans.total === 0) return { tone: 'idle', key: 'noTasks' };
  return { tone: 'ok', key: 'allGood', count: s.plans.total };
}
