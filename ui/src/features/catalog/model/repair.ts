/**
 * "Reparar" a version (SDD §10.8): when it is offered and what to say about its outcome. The
 * backend decides what can be repaired; the UI only reads the states it sends.
 */
import type { VersionDto } from '@/lib/contracts';
import type { VersionRepairDto } from '@/lib/contracts-destinations';
import type { Tone } from '@/design-system/tone';

const BAD_COPIES: readonly string[] = ['missing', 'corrupt', 'failed'];

/** Some copy of the version is not found, damaged or could not be delivered. */
export function needsRepair(v: Pick<VersionDto, 'status' | 'copies'>): boolean {
  if (v.status === 'deleted') return false;
  return v.status !== 'available' || (v.copies ?? []).some((c) => BAD_COPIES.includes(c.state));
}

/** One sentence of the toast: its text key (`ops.repair.*`) and the destinations it names. */
export interface RepairNote {
  key: 'recovered' | 'queued' | 'waiting' | 'locked' | 'away' | 'unreachable' | 'notTargets' | 'nothing';
  names: string[];
}

export function repairNotes(r: VersionRepairDto): RepairNote[] {
  const notes: RepairNote[] = [];
  const add = (key: RepairNote['key'], names: string[]) => names.length > 0 && notes.push({ key, names });
  add('recovered', r.recovered);
  // Locked or away, nothing can be read yet: "guardándola" would not be true.
  if (r.lockedSources.length > 0 || r.awaySources.length > 0) {
    add('locked', r.lockedSources);
    add('away', r.awaySources);
  } else {
    add('queued', r.queued);
    add('waiting', r.waiting);
  }
  add('unreachable', r.unreachable);
  add('notTargets', r.notTargets);
  return notes.length > 0 ? notes : [{ key: 'nothing', names: [] }];
}

export function repairTone(r: VersionRepairDto): Tone {
  if (r.lockedSources.length > 0 || r.awaySources.length > 0 || r.unreachable.length > 0 || r.notTargets.length > 0) return 'warn';
  return r.queued.length > 0 || r.waiting.length > 0 ? 'info' : 'ok';
}
