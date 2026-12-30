import { describe, expect, it } from 'vitest';
import type { VersionCopyDto, VersionRepairDto } from '@/lib/contracts-destinations';
import { needsRepair, repairNotes, repairTone } from './repair';

const copy = (state: string): VersionCopyDto => ({
  destinationId: state,
  destinationName: state,
  kind: 'thisMac',
  role: 'copy',
  state,
  encrypted: false,
});

const outcome = (patch: Partial<VersionRepairDto> = {}): VersionRepairDto => ({
  versionId: 'v',
  status: 'available',
  recovered: [],
  queued: [],
  waiting: [],
  unreachable: [],
  notTargets: [],
  lockedSources: [],
  awaySources: [],
  unrecoverable: false,
  ...patch,
});

describe('needsRepair', () => {
  it('is offered for a version or a single copy that is not usable', () => {
    expect(needsRepair({ status: 'missing' })).toBe(true);
    expect(needsRepair({ status: 'corrupt' })).toBe(true);
    for (const state of ['missing', 'corrupt', 'failed']) {
      expect(needsRepair({ status: 'available', copies: [copy('available'), copy(state)] })).toBe(true);
    }
  });

  it('is not offered when every copy is fine, waiting or gone on purpose', () => {
    expect(needsRepair({ status: 'available' })).toBe(false);
    expect(needsRepair({ status: 'available', copies: [copy('available'), copy('pending'), copy('deleted')] })).toBe(false);
    expect(needsRepair({ status: 'deleted', copies: [copy('missing')] })).toBe(false);
  });
});

describe('repairNotes', () => {
  it('says where it was found and where it is being stored', () => {
    const r = outcome({ recovered: ['Este Mac'], queued: ['NAS'], waiting: ['Pendrive'] });
    expect(repairNotes(r).map((n) => n.key)).toEqual(['recovered', 'queued', 'waiting']);
    expect(repairTone(r)).toBe('info');
    expect(repairTone(outcome({ recovered: ['Este Mac'] }))).toBe('ok');
  });

  it('asks to unlock instead of saying it is being stored', () => {
    const r = outcome({ queued: ['Este Mac'], lockedSources: ['Pendrive'] });
    expect(repairNotes(r)).toEqual([{ key: 'locked', names: ['Pendrive'] }]);
    expect(repairTone(r)).toBe('warn');
  });

  it('names the disconnected destination it needs', () => {
    const r = outcome({ queued: ['Este Mac'], awaySources: ['Pendrive'] });
    expect(repairNotes(r)).toEqual([{ key: 'away', names: ['Pendrive'] }]);
    expect(repairTone(r)).toBe('warn');
  });

  it('always says something', () => {
    expect(repairNotes(outcome())).toEqual([{ key: 'nothing', names: [] }]);
  });
});
