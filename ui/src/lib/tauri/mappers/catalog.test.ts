import { describe, expect, it } from 'vitest';
import type { VersionDto } from '@/lib/contracts';
import {
  activityFiltersToBackend,
  mergePages,
  minLevelOf,
  newerActivityFirst,
  newerVersionFirst,
  pageFromBackend,
  pageToBackend,
  runOutcomeFilterToBackend,
  runOutcomeFromBackend,
  versionFiltersToBackend,
} from './catalog';
import { dropNulls } from './common';

describe('dropNulls', () => {
  it('removes null fields deeply and keeps everything else', () => {
    expect(dropNulls({ a: 1, b: null, c: { d: null, e: [{ f: null, g: 0 }] }, h: false, i: '' })).toEqual({
      a: 1,
      c: { e: [{ g: 0 }] },
      h: false,
      i: '',
    });
    expect(dropNulls([null, 1])).toEqual([null, 1]);
  });
});

const ANY = { serverId: null, groupId: null, planId: null, kind: null, statuses: [], pinnedOnly: false, from: null, to: null, search: null };

describe('version filters', () => {
  it('an empty filter is one query for everything', () => {
    expect(versionFiltersToBackend({})).toEqual([ANY]);
  });
  it('passes single values, dates and the trimmed search through', () => {
    expect(
      versionFiltersToBackend({ serverIds: ['s1'], planIds: ['p1'], kinds: ['files'], from: 'a', to: 'b', search: '  zip ', statuses: ['deleted'] }),
    ).toEqual([{ serverId: 's1', groupId: null, planId: 'p1', kind: 'files', statuses: ['deleted'], pinnedOnly: false, from: 'a', to: 'b', search: 'zip' }]);
  });
  it('one query per combination of several servers, tasks and kinds', () => {
    const out = versionFiltersToBackend({ serverIds: ['s1', 's2'], kinds: ['database', 'files'] });
    expect(out.map((f) => [f.serverId, f.kind])).toEqual([
      ['s1', 'database'],
      ['s1', 'files'],
      ['s2', 'database'],
      ['s2', 'files'],
    ]);
  });
  it('one query per server group (the backend takes one)', () => {
    const out = versionFiltersToBackend({ groupIds: ['g1', 'ungrouped'], serverIds: ['s1'] });
    expect(out.map((f) => [f.groupId, f.serverId])).toEqual([
      ['g1', 's1'],
      ['ungrouped', 's1'],
    ]);
  });
  it('maps the "pinned" status chip to pinnedOnly', () => {
    expect(versionFiltersToBackend({ statuses: ['pinned'] })).toEqual([{ ...ANY, statuses: ['available'], pinnedOnly: true }]);
    // Pinned versions are available: one query.
    expect(versionFiltersToBackend({ statuses: ['available', 'pinned'] })).toEqual([{ ...ANY, statuses: ['available'] }]);
    // Pinned + deleted: two disjoint queries.
    expect(versionFiltersToBackend({ statuses: ['pinned', 'deleted'] })).toEqual([
      { ...ANY, statuses: ['available'], pinnedOnly: true },
      { ...ANY, statuses: ['deleted'] },
    ]);
  });
});

describe('activity filters', () => {
  it('maps levels to the minimum level and fans out servers × tasks', () => {
    expect(minLevelOf(undefined)).toBeNull();
    expect(minLevelOf(['error', 'warn'])).toBe('warn');
    const out = activityFiltersToBackend({ categories: ['run'], levels: ['warn', 'error'], serverIds: ['s1'], planIds: ['p1', 'p2'], search: ' ' });
    expect(out).toEqual([
      { categories: ['run'], minLevel: 'warn', serverId: 's1', groupId: null, planId: 'p1', runId: null, from: null, to: null, search: null },
      { categories: ['run'], minLevel: 'warn', serverId: 's1', groupId: null, planId: 'p2', runId: null, from: null, to: null, search: null },
    ]);
  });
});

describe('pages', () => {
  it('converts aligned windows to backend pages', () => {
    expect(pageToBackend({ offset: 400, limit: 200 })).toEqual({ page: 2, pageSize: 200 });
    expect(pageToBackend({ offset: 0, limit: 200 })).toEqual({ page: 0, pageSize: 200 });
    expect(pageToBackend({ offset: 10, limit: 200 })).toBeNull();
    expect(pageToBackend({ offset: 0, limit: 600 })).toBeNull();
  });
  it('maps a backend page to {items, total, offset}', () => {
    expect(pageFromBackend({ items: [1, 2], total: 7, page: 1, pageSize: 2 }, (n) => n * 10)).toEqual({ items: [10, 20], total: 7, offset: 2 });
  });
  it('merges disjoint queries newest first and cuts the window', () => {
    const v = (id: string, createdAt: string) => ({ id, createdAt }) as VersionDto;
    const out = mergePages(
      [
        { items: [v('a', '2026-11-03'), v('b', '2026-11-01')], total: 2 },
        { items: [v('c', '2026-11-02'), v('d', '2026-10-30')], total: 5 },
      ],
      { offset: 1, limit: 2 },
      newerVersionFirst,
    );
    expect(out).toEqual({ items: [v('c', '2026-11-02'), v('b', '2026-11-01')], total: 7, offset: 1 });
  });
  it('orders activity by time, then id', () => {
    const a = (id: number, ts: string) => ({ id, ts }) as Parameters<typeof newerActivityFirst>[0];
    expect([a(1, 'x'), a(3, 'y'), a(2, 'y')].sort(newerActivityFirst).map((e) => e.id)).toEqual([3, 2, 1]);
  });
});

describe('run outcomes', () => {
  it('passes the heatmap filter and rows through', () => {
    expect(runOutcomeFilterToBackend({ from: 'f' })).toEqual({ from: 'f', serverIds: [], planIds: [] });
    expect(runOutcomeFilterToBackend({ from: 'f', serverIds: ['s'], planIds: ['p'] })).toEqual({ from: 'f', serverIds: ['s'], planIds: ['p'] });
    const row = { runId: 'r', planId: 'p', serverId: 's', endedAt: 'e', outcome: 'warnings' as const };
    expect(runOutcomeFromBackend({ ...row, startedAt: 'b', durationMs: 1200, error: null })).toEqual({ ...row, startedAt: 'b', durationMs: 1200 });
    expect(runOutcomeFromBackend({ ...row, startedAt: null, durationMs: 0, error: 'boom' })).toEqual({ ...row, durationMs: 0, error: 'boom' });
  });
});
