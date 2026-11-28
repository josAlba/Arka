import { describe, expect, it } from 'vitest';
import type { RunOutcomeDto, VersionDto } from '@/lib/contracts';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { latestVersions, normalise, recentRuns, taskTargets, trend } from './model';

const run = (id: string, endedAt: string): RunOutcomeDto => ({ runId: id, planId: 'p', serverId: 's', endedAt, outcome: 'succeeded' });

function version(id: string, createdAt: string, over: Partial<VersionDto> = {}): VersionDto {
  return {
    id, planId: 'p', planName: 'shop', serverId: 's', serverName: 'web-01', kind: 'database', createdAt, file: `web-01/db-shop/${id}.zip`,
    absolutePath: '', originalSize: 10, storedSize: 5, sha256: 'x', durationMs: 1000, contents: '', pinned: false, status: 'available',
    trigger: 'scheduled', warnings: 0, ...over,
  };
}

const dest = (id: string, isDefault = false): DestinationDto => ({ id, isDefault, name: id }) as unknown as DestinationDto; // only the fields the model reads

describe('task detail model', () => {
  it('lists the newest runs first', () => {
    const runs = [run('a', '2026-11-01T00:00:00Z'), run('b', '2026-11-03T00:00:00Z'), run('c', '2026-11-02T00:00:00Z')];
    expect(recentRuns(runs, 2).map((r) => r.runId)).toEqual(['b', 'c']);
  });

  it('keeps deleted versions out of the latest list, and the trend oldest first', () => {
    const vs = [version('3', '2026-11-03T00:00:00Z', { storedSize: 9 }), version('2', '2026-11-02T00:00:00Z', { status: 'deleted' }), version('1', '2026-11-01T00:00:00Z')];
    expect(latestVersions(vs).map((v) => v.id)).toEqual(['3', '1']);
    expect(trend(vs).map((p) => p.at)).toEqual(['2026-11-01T00:00:00Z', '2026-11-02T00:00:00Z', '2026-11-03T00:00:00Z']);
    expect(normalise([0, 5, 10])).toEqual([0, 0.5, 1]);
    expect(normalise([0, 0])).toEqual([0, 0]);
  });

  it('falls back to Este Mac and counts the copies of each destination', () => {
    const vs = [
      version('1', '2026-11-01T00:00:00Z', {
        copies: [
          { destinationId: 'mac', state: 'available' },
          { destinationId: 'usb', state: 'pending' },
        ] as VersionDto['copies'],
      }),
    ];
    expect(taskTargets({}, [dest('mac', true)], vs).map((t) => [t.target.destinationId, t.target.role, t.available])).toEqual([['mac', 'primary', 1]]);
    const both = taskTargets(
      { targets: [{ destinationId: 'usb', role: 'copy' }, { destinationId: 'mac', role: 'primary' }] },
      [dest('mac', true), dest('usb')],
      vs,
    );
    expect(both.map((t) => [t.target.destinationId, t.pending])).toEqual([['mac', 0], ['usb', 1]]);
  });
});
