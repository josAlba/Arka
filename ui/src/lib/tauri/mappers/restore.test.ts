import { describe, expect, it } from 'vitest';
import type { RestoreDetailDto as BDetail, RestorePlanDto as BPlan, RestorePreviewDto as BPreview, VersionContentsDto as BContents } from '@/bindings';
import {
  previewRestoreToBackend,
  restoreDetailFromBackend,
  restorePhaseOutcome,
  restorePlanFromBackend,
  restorePreviewFromBackend,
  restoreProgressFromBackend,
  restoreStateFromBackend,
  startRestoreToBackend,
  versionContentsFromBackend,
} from './restore';

const v = (id: string, createdAt: string) => ({
  id,
  createdAt,
  storedSize: 10,
  originalSize: 20,
  pinned: false,
  status: 'available' as const,
  restorable: true,
  contents: '42 tablas',
  warnings: 0,
});

describe('restore mappers', () => {
  it('GetRestorePlan: drops nulls and keeps every lane oldest first', () => {
    const plan: BPlan = {
      serverId: 's',
      serverName: 'web-01',
      at: '2026-11-26T12:00:00Z',
      gapSeconds: null,
      gapWarning: false,
      lanes: [
        { planId: 'p', planName: 'shop (MySQL)', kind: 'database', access: 'mysql', title: 'shop', selectedVersionId: null, versions: [v('b', '2026-11-26T03:15:00Z'), v('a', '2026-11-25T03:15:00Z')] },
      ],
    };
    const out = restorePlanFromBackend(plan);
    expect(out.lanes[0]?.versions.map((x) => x.id)).toEqual(['a', 'b']);
    expect('gapSeconds' in out).toBe(false);
    expect('selectedVersionId' in (out.lanes[0] ?? {})).toBe(false);
  });

  it('GetVersionContents: folders first, then by name', () => {
    const c: BContents = {
      versionId: 'v',
      kind: 'files',
      database: null,
      tables: [],
      dir: '',
      totalFiles: 3,
      totalBytes: 30,
      entries: [
        { name: 'z.txt', path: 'z.txt', isDir: false, size: 1, files: 1, modifiedAt: null },
        { name: 'b', path: 'b', isDir: true, size: 1, files: 1, modifiedAt: null },
        { name: 'a.txt', path: 'a.txt', isDir: false, size: 1, files: 1, modifiedAt: null },
      ],
    };
    expect(versionContentsFromBackend(c).entries.map((e) => e.name)).toEqual(['b', 'a.txt', 'z.txt']);
  });

  it('PreviewRestore / StartRestore: the targets as the bindings take them', () => {
    const items = [
      { versionId: 'v1', target: { kind: 'database' as const, serverId: 's', access: 'mysql' as const, database: ' shop ', mode: 'createNew' as const, confirmedName: 'shop', tables: [] } },
      { versionId: 'v2', target: { kind: 'database' as const, serverId: 's', database: 'shop', mode: 'replaceExisting' as const, confirmedName: 'shop', tables: ['orders'] } },
      { versionId: 'v3', target: { kind: 'localFolder' as const, path: ' /Users/ana/R ', conflict: 'keepBoth' as const, subset: ['a'] } },
      { versionId: 'v4', target: { kind: 'serverFiles' as const, serverId: 's', access: 'sftp' as const, root: '/var/www', conflict: 'skip' as const, subset: [] } },
    ];
    expect(previewRestoreToBackend({ items, safetyBackup: true }).items).toEqual([
      // A new database never sends a confirmation; "every table" is null.
      { versionId: 'v1', target: { kind: 'database', serverId: 's', access: 'mysql', database: 'shop', mode: 'createNew', confirmedName: null, tables: null } },
      { versionId: 'v2', target: { kind: 'database', serverId: 's', access: null, database: 'shop', mode: 'replaceExisting', confirmedName: 'shop', tables: ['orders'] } },
      { versionId: 'v3', target: { kind: 'localFolder', path: '/Users/ana/R', conflict: 'keepBoth', subset: ['a'] } },
      { versionId: 'v4', target: { kind: 'serverFiles', serverId: 's', access: 'sftp', root: '/var/www', conflict: 'skip', subset: [] } },
    ]);
    expect(startRestoreToBackend({ items: [], safetyBackup: false })).toEqual({ items: [], pointInTime: null, safetyBackup: false });
    expect(startRestoreToBackend({ items: [], pointInTime: '2026-11-26T03:30:00Z', safetyBackup: true }).pointInTime).toBe('2026-11-26T03:30:00Z');
  });

  it('PreviewRestore: items by index, problems without nulls', () => {
    const p: BPreview = {
      problemKey: null,
      safetyBackup: true,
      totalBytes: 3,
      items: [
        { index: 1, problemKey: 'errors.connector', problemDetails: 'timeout', databaseExists: null, conflicts: 0, conflictSamples: [], writes: 0, bytes: 0, destructive: false, safetyPlanId: null },
        { index: 0, problemKey: null, problemDetails: null, databaseExists: true, conflicts: 0, conflictSamples: [], writes: 42, bytes: 3, destructive: true, safetyPlanId: 'p' },
      ],
    };
    const out = restorePreviewFromBackend(p);
    expect(out.items.map((i) => i.index)).toEqual([0, 1]);
    expect(out.items[0]).toMatchObject({ databaseExists: true, safetyPlanId: 'p' });
    expect(out.items[1]).toMatchObject({ problemKey: 'errors.connector', problemDetails: 'timeout' });
    expect('problemKey' in out).toBe(false);
  });

  it('GetRestoreDetail: database first, phases in order, outcomes narrowed', () => {
    const phase = (p: 'preparing' | 'restoring', at: string, outcome: string | null) => ({ phase: p, startedAt: at, finishedAt: outcome ? at : null, bytes: 0, items: 0, outcome });
    const item = (id: string, kind: 'database' | 'files') => ({
      id,
      versionId: 'v',
      versionFile: 'x.zip',
      versionCreatedAt: '2026-11-26T03:15:00Z',
      kind,
      planId: 'p',
      planName: 'shop (MySQL)',
      target: kind === 'database'
        ? { kind: 'database' as const, serverId: 's', serverName: 'web-01', access: 'mysql' as const, database: 'shop', mode: 'replaceExisting' as const, tables: null }
        : { kind: 'localFolder' as const, path: '/x', conflict: 'skip' as const, subset: [] },
      resourcePlanId: null,
      state: 'running' as const,
      phase: 'restoring' as const,
      phases: [phase('restoring', '2026-11-26T10:00:05Z', null), phase('preparing', '2026-11-26T10:00:00Z', 'completed')],
      error: null,
      warnings: 0,
      restoredItems: 0,
      restoredBytes: 0,
      skipped: 0,
      durationMs: null,
    });
    const d: BDetail = {
      summary: { id: 'r', createdAt: '2026-11-26T10:00:00Z', startedAt: null, finishedAt: null, durationMs: null, state: 'running', pointInTime: null, servers: [{ id: 's', name: 'web-01' }], kinds: ['files', 'database'], items: 2, succeeded: 0, failed: 0, title: 't', safetyVersionIds: [] },
      items: [item('f', 'files'), item('d', 'database')],
      safetyBackup: { enabled: true, runIds: ['run'], versionIds: ['sv'] },
      logPath: '~/Library/Logs/Arka/runs/r.log',
      log: [{ ts: '2026-11-26T10:00:00Z', level: 'info', message: 'hola' }],
    };
    const out = restoreDetailFromBackend(d);
    expect(out.items.map((i) => i.id)).toEqual(['d', 'f']);
    expect(out.items[0]?.phases.map((p) => [p.phase, p.outcome])).toEqual([
      ['preparing', 'completed'],
      ['restoring', undefined],
    ]);
    expect(out.items[0]?.target).toEqual({ kind: 'database', serverId: 's', serverName: 'web-01', access: 'mysql', database: 'shop', mode: 'replaceExisting' });
    expect(out.safetyBackup.versionIds).toEqual(['sv']);
    expect(restorePhaseOutcome('weird')).toBeUndefined();
  });

  it('events: progress and state without nulls', () => {
    expect(restoreProgressFromBackend([{ restoreId: 'r', itemId: 'i', serverId: null, planId: 'p', phase: 'restoring', bytesDone: 1, bytesTotal: null, itemsDone: 0, itemsTotal: null, throughputBps: 5, etaS: null, currentItem: null }])).toEqual([
      { restoreId: 'r', itemId: 'i', planId: 'p', phase: 'restoring', bytesDone: 1, itemsDone: 0, throughputBps: 5 },
    ]);
    expect(restoreStateFromBackend({ restoreId: 'r', state: 'succeeded', itemId: null, itemState: null, phase: null, serverId: null, planId: null })).toEqual({ restoreId: 'r', state: 'succeeded' });
  });
});
