import { describe, expect, it } from 'vitest';
import type { RestoreLaneDto, RestoreVersionPointDto, ServerDto } from '@/lib/contracts';
import { resolveAt, resolveLane } from '@/lib/restore-resolver';
import { draftFromPreset, draftToItems, emptyDraft, reduce, withTargets, type RestoreDraft } from './draft';
import { isValidDbName, proposedDbName, uniqueDbName } from './naming';
import { checkState, isCovered, ROOT, selectionToSubset, toggleEntry } from './selection';
import { axisTicks, defaultRange, snap, stepTo, tOf, timeWindow, xOf } from './timeline';
import { firstInvalidStep, isAbsolutePath, stepIssues, type ValidationContext } from './validation';

const H = 3_600_000;
const T0 = Date.parse('2026-11-26T12:00:00Z');

function point(id: string, at: number, restorable = true): RestoreVersionPointDto {
  return { id, createdAt: new Date(at).toISOString(), storedSize: 1, originalSize: 2, pinned: false, status: restorable ? 'available' : 'corrupt', restorable, contents: '', warnings: 0 };
}

const DB: RestoreLaneDto = {
  planId: 'plan-shop',
  planName: 'shop (MySQL)',
  kind: 'database',
  access: 'mysql',
  title: 'shop',
  versions: [point('d1', T0 - 48 * H), point('d2', T0 - 24 * H), point('d3', T0 - 9 * H, false), point('d4', T0 - 8 * H)],
};
const FILES: RestoreLaneDto = {
  planId: 'plan-www',
  planName: '/var/www (SFTP)',
  kind: 'files',
  access: 'sftp',
  title: '/var/www',
  versions: [point('f1', T0 - 47 * H), point('f2', T0 - 23 * H), point('f3', T0 - 7 * H)],
};
const LANES = [DB, FILES];

const SERVER = { id: 'srv', name: 'web-01', accesses: ['mysql', 'sftp'], planIds: ['plan-shop', 'plan-www'] } as unknown as ServerDto; // only the fields the rules read

describe('PointInTimeResolver (cursor)', () => {
  it('picks the last restorable version at or before the instant', () => {
    expect(resolveLane(DB.versions, T0)?.id).toBe('d4');
    expect(resolveLane(DB.versions, T0 - 8.5 * H)?.id).toBe('d2'); // d3 is corrupt
    expect(resolveLane(DB.versions, T0 - 24 * H)?.id).toBe('d2'); // ≤, exact instant
    expect(resolveLane(DB.versions, T0 - 100 * H)).toBeUndefined();
  });

  it('breaks ties by the greater id', () => {
    expect(resolveLane([point('a', T0), point('b', T0)], T0)?.id).toBe('b');
  });

  it('measures the gap and warns above one hour', () => {
    const close = resolveAt(LANES, T0);
    expect(close.picked['plan-shop']?.id).toBe('d4');
    expect(close.picked['plan-www']?.id).toBe('f3');
    expect(close.gapSeconds).toBe(3_600);
    expect(close.warns).toBe(false);
    const far = resolveAt(LANES, T0 - 7.5 * H);
    expect(far.picked['plan-www']?.id).toBe('f2');
    expect(far.gapSeconds).toBe(15 * 3_600);
    expect(far.warns).toBe(true);
  });

  it('a pin overrides the cursor in its lane only', () => {
    const r = resolveAt(LANES, T0, { 'plan-www': 'f1' });
    expect(r.picked['plan-shop']?.id).toBe('d4');
    expect(r.picked['plan-www']?.id).toBe('f1');
  });
});

describe('timeline geometry', () => {
  const w = { from: T0 - 100 * H, to: T0 };

  it('maps instants to x and back', () => {
    expect(xOf(T0 - 50 * H, w, 1000)).toBe(500);
    expect(tOf(250, w, 1000)).toBe(T0 - 75 * H);
    expect(tOf(-40, w, 1000)).toBe(w.from);
  });

  it('snaps to a version within the tolerance', () => {
    const pts = [T0 - 50 * H];
    expect(snap(T0 - 50.3 * H, pts, w, 1000)).toBe(T0 - 50 * H);
    expect(snap(T0 - 60 * H, pts, w, 1000)).toBe(T0 - 60 * H);
  });

  it('steps to the previous / next version with the keyboard', () => {
    const pts = [1, 5, 9];
    expect(stepTo(5, pts, -1)).toBe(1);
    expect(stepTo(5, pts, 1)).toBe(9);
    expect(stepTo(1, pts, -1)).toBeUndefined();
  });

  it('opens a window that shows the versions', () => {
    expect(defaultRange(LANES, T0)).toBe('7d');
    const all = timeWindow(LANES, T0, 'all');
    expect(all.from).toBeLessThan(T0 - 48 * H);
    expect(all.to).toBeGreaterThan(T0);
    expect(axisTicks(timeWindow(LANES, T0, '7d')).every((t) => t.kind === 'day')).toBe(true);
    expect(axisTicks(timeWindow(LANES, T0, '24h')).some((t) => t.kind === 'hour')).toBe(true);
  });
});

describe('names', () => {
  it('proposes shop_restaurada_YYYYMMDD from the date of the version', () => {
    expect(proposedDbName('shop', '2026-11-26T03:15:00')).toBe('shop_restaurada_20261126');
    const long = proposedDbName('x'.repeat(80), '2026-11-26T03:15:00');
    expect(long).toHaveLength(64);
    expect(isValidDbName(long)).toBe(true);
  });

  it('validates identifiers and finds a free one', () => {
    expect(isValidDbName('shop-2')).toBe(false);
    expect(isValidDbName('shop_2')).toBe(true);
    expect(uniqueDbName('a', new Set(['a', 'a_2']))).toBe('a_3');
  });
});

describe('selection of a files version (diff against the lazy tree)', () => {
  const tree: Record<string, string[]> = {
    [ROOT]: ['shop', 'blog'],
    shop: ['shop/app', 'shop/public', 'shop/storage'],
    'shop/public': ['shop/public/img', 'shop/public/index.php'],
  };
  const childrenOf = (dir: string) => tree[dir];

  it('starts with everything: the subset is empty', () => {
    expect(selectionToSubset([ROOT])).toEqual([]);
    expect(checkState([ROOT], 'shop/public/img')).toBe(true);
  });

  it('unchecking a file inside a checked folder keeps its siblings', () => {
    const sel = toggleEntry([ROOT], 'shop/public/index.php', childrenOf);
    expect(selectionToSubset(sel)).toEqual(['blog', 'shop/app', 'shop/public/img', 'shop/storage']);
    expect(isCovered(sel, 'shop/public/index.php')).toBe(false);
    expect(checkState(sel, 'shop')).toBe('mixed');
    expect(checkState(sel, ROOT)).toBe('mixed');
  });

  it('checking it again folds the folders back up to the root', () => {
    const sel = toggleEntry(toggleEntry([ROOT], 'shop/public/index.php', childrenOf), 'shop/public/index.php', childrenOf);
    expect(sel).toEqual([ROOT]);
  });

  it('checking a folder drops what was selected inside it', () => {
    const sel = toggleEntry(['shop/public/img'], 'shop/public', childrenOf);
    expect(sel).toEqual(['shop/public']);
    expect(toggleEntry(sel, 'shop/public', childrenOf)).toEqual([]);
  });
});

describe('draft → request', () => {
  const now = T0;

  function draft(): RestoreDraft {
    return withTargets({ ...emptyDraft(), serverId: 'srv', planIds: ['plan-shop', 'plan-www'] }, LANES);
  }

  it('defaults replace nothing: a new database, and the files at their path without overwriting', () => {
    const d = draft();
    const newName = proposedDbName('shop', DB.versions[3]?.createdAt ?? '');
    expect(d.targets['plan-shop']).toMatchObject({ kind: 'database', mode: 'createNew', newName, serverId: 'srv', allTables: true });
    expect(d.targets['plan-www']).toMatchObject({ kind: 'files', where: 'original', conflict: 'skip', selection: [ROOT] });
    const items = draftToItems(d, LANES, 'typed', now);
    expect(items).toEqual([
      { versionId: 'd4', target: { kind: 'database', serverId: 'srv', access: 'mysql', database: newName, mode: 'createNew' } },
      { versionId: 'f3', target: { kind: 'serverFiles', serverId: 'srv', access: 'sftp', root: '/var/www', conflict: 'skip', subset: [] } },
    ]);
  });

  it('replacing the database sends what was typed (previews assume it)', () => {
    const d = draft();
    const shop = d.targets['plan-shop'];
    if (shop?.kind !== 'database') throw new Error('target');
    const replaced = reduce(d, { type: 'target', planId: 'plan-shop', target: { ...shop, mode: 'replaceExisting' } });
    expect(draftToItems(replaced, LANES, 'typed', now)[0]?.target).toMatchObject({ database: 'shop', mode: 'replaceExisting', confirmedName: '' });
    expect(draftToItems(replaced, LANES, 'assume', now)[0]?.target).toMatchObject({ confirmedName: 'shop' });
  });

  it('"Deshacer" goes back over the originals: replace the database, overwrite the files', () => {
    const d = draftFromPreset({ serverId: 'srv', versionIds: ['d4', 'f3'], undo: true }, LANES);
    expect(d.targets['plan-shop']).toMatchObject({ kind: 'database', mode: 'replaceExisting' });
    expect(d.targets['plan-www']).toMatchObject({ kind: 'files', where: 'original', conflict: 'overwrite' });
  });

  it('a new database with some tables, and the files to a folder of this Mac', () => {
    let d = draft();
    d = reduce(d, { type: 'target', planId: 'plan-shop', target: { kind: 'database', serverId: 'srv', newName: proposedDbName('shop', DB.versions[3]?.createdAt ?? ''), nameTouched: false, mode: 'createNew', allTables: false, tables: ['orders'] } });
    d = reduce(d, { type: 'target', planId: 'plan-www', target: { kind: 'files', where: 'local', otherPath: '', localPath: ' /Users/ana/R ', conflict: 'keepBoth', selection: ['shop/app'] } });
    d = reduce(d, { type: 'at', at: T0 - 20 * H });
    const items = draftToItems(d, LANES, 'typed', now);
    expect(items[0]).toEqual({
      versionId: 'd2',
      target: { kind: 'database', serverId: 'srv', access: 'mysql', database: proposedDbName('shop', DB.versions[3]?.createdAt ?? ''), mode: 'createNew', tables: ['orders'] },
    });
    expect(items[1]).toEqual({ versionId: 'f2', target: { kind: 'localFolder', path: '/Users/ana/R', conflict: 'keepBoth', subset: ['shop/app'] } });
  });

  it('a preset from a version fixes it and chooses only its lane', () => {
    const d = draftFromPreset({ serverId: 'srv', versionIds: ['f1'] }, LANES);
    expect(d.planIds).toEqual(['plan-www']);
    expect(d.pins).toEqual({ 'plan-www': 'f1' });
    expect(Object.keys(d.targets)).toEqual(['plan-www']);
  });

  it('a preset with a selection restores only that file', () => {
    const d = draftFromPreset({ serverId: 'srv', versionIds: ['f1'], selection: ['shop/.env'] }, LANES);
    expect(d.targets['plan-www']).toMatchObject({ kind: 'files', where: 'original', selection: ['shop/.env'] });
  });

  it('changing the server starts over', () => {
    const d = reduce(draft(), { type: 'server', serverId: 'other', lanes: [] });
    expect(d).toMatchObject({ serverId: 'other', planIds: [], pins: {} });
  });
});

describe('validation of the steps', () => {
  const ctx = (extra: Partial<ValidationContext> = {}): ValidationContext => ({ lanes: LANES, servers: [SERVER], previewFresh: false, now: T0, ...extra });
  const base = withTargets({ ...emptyDraft(), serverId: 'srv', planIds: ['plan-shop', 'plan-www'] }, LANES);

  it('what / when', () => {
    expect(stepIssues('what', emptyDraft(), ctx())).toEqual(['noServer']);
    expect(stepIssues('what', { ...base, planIds: [] }, ctx())).toEqual(['noResource']);
    expect(stepIssues('when', { ...base, at: T0 - 100 * H }, ctx())).toEqual(['noVersion']);
    expect(stepIssues('when', base, ctx())).toEqual([]);
  });

  it('where: names, paths, tables, and what the preview found', () => {
    const shop = base.targets['plan-shop'];
    const www = base.targets['plan-www'];
    if (shop?.kind !== 'database' || www?.kind !== 'files') throw new Error('targets');
    const d = { ...base, targets: { 'plan-shop': { ...shop, mode: 'createNew' as const, newName: 'bad-name', allTables: false }, 'plan-www': { ...www, where: 'otherPath' as const, otherPath: 'relative', selection: [] } } };
    expect(stepIssues('where', d, ctx())).toEqual(['dbName', 'noTables', 'path', 'nothingSelected']);
    expect(isAbsolutePath('/srv/../etc')).toBe(false);
    expect(isAbsolutePath('/srv/www-restaurado')).toBe(true);
    // The folder of a Windows computer, as its Explorer writes it.
    expect(isAbsolutePath('C:\\Users\\ana\\Restaurado')).toBe(true);
    expect(isAbsolutePath('C:\\Users\\..\\Windows')).toBe(false);
    const item = { index: 0, databaseExists: true, conflicts: 0, conflictSamples: [], writes: 1, bytes: 1, destructive: false };
    const preview = { items: [item], safetyBackup: false, totalBytes: 1 };
    expect(stepIssues('where', base, ctx({ preview, previewFresh: true }))).toEqual(['dbExists']);
    const missing = { ...preview, items: [{ ...item, databaseExists: false, destructive: true }] };
    const replaced = { ...base, targets: { ...base.targets, 'plan-shop': { ...shop, mode: 'replaceExisting' as const } } };
    expect(stepIssues('where', replaced, ctx({ preview: missing, previewFresh: true }))).toEqual(['dbMissing']);
  });

  it('safety: nothing to type by default; a replaced database and overwritten server files are typed', () => {
    expect(stepIssues('safety', base, ctx())).toEqual([]);
    const shop = base.targets['plan-shop'];
    const www = base.targets['plan-www'];
    if (shop?.kind !== 'database' || www?.kind !== 'files') throw new Error('targets');
    const replaced = reduce(base, { type: 'target', planId: 'plan-shop', target: { ...shop, mode: 'replaceExisting' } });
    expect(stepIssues('safety', replaced, ctx())).toEqual(['confirm']);
    expect(stepIssues('safety', reduce(replaced, { type: 'confirm', planId: 'plan-shop', text: 'shop ' }), ctx())).toEqual([]);
    expect(firstInvalidStep(replaced, ctx())).toBe('safety');
    // Overwriting on the server: its folder (the other path when there is one).
    const overwrite = reduce(base, { type: 'target', planId: 'plan-www', target: { ...www, conflict: 'overwrite' } });
    expect(stepIssues('safety', overwrite, ctx())).toEqual(['confirm']);
    expect(stepIssues('safety', reduce(overwrite, { type: 'confirm', planId: 'plan-www', text: '/var/www' }), ctx())).toEqual([]);
    const other = reduce(base, { type: 'target', planId: 'plan-www', target: { ...www, where: 'otherPath', otherPath: '/srv/web', conflict: 'overwrite' } });
    expect(stepIssues('safety', reduce(other, { type: 'confirm', planId: 'plan-www', text: '/var/www' }), ctx())).toEqual(['confirm']);
    expect(stepIssues('safety', reduce(other, { type: 'confirm', planId: 'plan-www', text: '/srv/web' }), ctx())).toEqual([]);
    // A folder of this Mac, or keeping both: nothing on the server is overwritten.
    const local = reduce(base, { type: 'target', planId: 'plan-www', target: { ...www, where: 'local', localPath: '/Users/ana/R', conflict: 'overwrite' } });
    expect(stepIssues('safety', local, ctx())).toEqual([]);
    const keepBoth = reduce(base, { type: 'target', planId: 'plan-www', target: { ...www, conflict: 'keepBoth' } });
    expect(stepIssues('safety', keepBoth, ctx())).toEqual([]);
  });

  it('summary: waits for a fresh preview without problems', () => {
    const ok = { items: [], safetyBackup: true, totalBytes: 0 };
    expect(stepIssues('summary', base, ctx())).toEqual(['previewPending']);
    expect(stepIssues('summary', base, ctx({ preview: ok, previewFresh: true }))).toEqual([]);
    expect(stepIssues('summary', base, ctx({ preview: { ...ok, problemKey: 'errors.validation.overlappingRestoreTargets' }, previewFresh: true }))).toEqual(['problem']);
  });
});
