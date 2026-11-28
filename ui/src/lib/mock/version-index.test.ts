import { describe, expect, it, vi } from 'vitest';
import type { VersionDto } from '../contracts';
import { createMockBackend, type MockBackend } from '.';
import { INDEX_DAYS } from './version-index';

const NOW = Date.now();

function versionsOf(m: MockBackend, planId: string): VersionDto[] {
  return m.engine.planDetail(planId, NOW).versions.filter((v) => v.status === 'available');
}

function setup() {
  const m = createMockBackend({ autoStart: false });
  return { m, idx: m.versionIndex };
}

describe('mock version index · report', () => {
  it('a recent files version has a full report: tree, phases, host, server and log', () => {
    const { m, idx } = setup();
    const [v] = versionsOf(m, 'plan-www');
    if (!v) throw new Error('no version');
    const r = idx.report(v.id, NOW);
    expect(r.hasIndex).toBe(true);
    expect(r.summary.versionId).toBe(v.id);
    expect(r.host?.os).toBe('macOS');
    expect(r.server?.name).toBe('web-01');
    expect(r.phases.length).toBeGreaterThan(0);
    expect(r.log.length).toBeGreaterThan(0);
    expect(r.tables).toEqual([]);
    expect(r.tree?.files).toBeGreaterThan(100);
    expect(r.tree?.byType[0]?.label).toMatch(/^\./);
    // SFTP gives neither ctime nor btime.
    expect(r.tree?.hasCtime).toBe(false);
    expect(r.tree?.largest[0]?.sha256).toMatch(/^[0-9a-f]{64}$/);
  });

  it('a database version has tables with DDL and fingerprints, and objects', () => {
    const { m, idx } = setup();
    const [v] = versionsOf(m, 'plan-shop');
    if (!v) throw new Error('no version');
    const r = idx.report(v.id, NOW);
    const orders = r.tables.find((t) => t.name === 'orders');
    expect(orders?.createSql).toContain('CREATE TABLE `orders`');
    expect(orders?.dumpSha256).toMatch(/^[0-9a-f]{64}$/);
    expect(orders?.rows).toBeGreaterThan(0);
    expect(r.objects.map((o) => o.kind)).toEqual(expect.arrayContaining(['view', 'procedure', 'trigger', 'event']));
    expect(r.tree).toBeUndefined();
  });

  it(`versions older than ${INDEX_DAYS} days predate the index: only the summary`, () => {
    const { m, idx } = setup();
    const old = versionsOf(m, 'plan-api').find((v) => NOW - Date.parse(v.createdAt) > INDEX_DAYS * 86_400_000);
    if (!old) throw new Error('no old version');
    const r = idx.report(old.id, NOW);
    expect(r.hasIndex).toBe(false);
    expect(r.summary.sha256).toBe(old.sha256);
    expect(r.phases).toEqual([]);
    expect(idx.files(old.id, '').hasIndex).toBe(false);
  });

  it('is deterministic', () => {
    const a = setup();
    const b = setup();
    const id = versionsOf(a.m, 'plan-www')[2]?.id ?? '';
    expect(a.idx.files(id, 'shop').entries).toEqual(b.idx.files(id, 'shop').entries);
  });
});

describe('mock version index · tree', () => {
  it('lists one folder: folders first, with sizes, counts and metadata', () => {
    const { m, idx } = setup();
    const id = versionsOf(m, 'plan-www')[0]?.id ?? '';
    const root = idx.files(id, '');
    expect(root.entries.map((e) => e.name)).toEqual(['blog', 'shop']);
    const shop = idx.files(id, 'shop');
    const firstFile = shop.entries.findIndex((e) => !e.isDir);
    expect(shop.entries.slice(0, firstFile).every((e) => e.isDir)).toBe(true);
    const env = shop.entries.find((e) => e.name === '.env');
    expect(env?.file).toMatchObject({ owner: 'www-data', group: 'www-data', mode: 0o600, kind: 'file' });
    expect(env?.file?.ctime).toBeUndefined();
    const vendor = shop.entries.find((e) => e.name === 'vendor');
    expect(vendor?.files).toBeGreaterThan(5);
    expect(() => idx.files(id, 'nope')).toThrow();
  });
});

describe('mock version index · search', () => {
  it('finds a file in several versions, newest first, with fingerprint changes on its timeline', () => {
    const { idx } = setup();
    const res = idx.search({ query: 'wp-config.php', planId: 'plan-www' });
    expect(res.groups.length).toBeGreaterThan(3);
    const dates = res.groups.map((g) => g.createdAt);
    expect([...dates].sort().reverse()).toEqual(dates);
    const tl = res.timelines.find((t) => t.path === 'blog/wp-config.php');
    expect(tl?.points.length).toBe(res.groups.length);
    expect(tl?.changes).toBeGreaterThan(0);
    expect(tl?.points[0]?.changed).toBe(true);
    expect(tl?.changes).toBe((tl?.points.filter((p) => p.changed).length ?? 0) - 1);
  });

  it('counts the versions it could not search (no index)', () => {
    const { idx } = setup();
    const res = idx.search({ query: 'config.php', planId: 'plan-legacy' });
    expect(res.versionsWithoutIndex).toBeGreaterThan(0);
    expect(res.versionsScanned).toBeGreaterThan(0);
  });

  it('the legacy task has versions with and without index on any weekday', () => {
    // Its weekly runs fall on either side of a 30-day cutoff depending on the day: the mock
    // decides it explicitly when the story is built (`markPreIndexVersions`).
    for (let day = 0; day < 7; day++) {
      vi.useFakeTimers();
      try {
        vi.setSystemTime(new Date(Date.UTC(2026, 10, 23 + day, 1, 30)));
        const m = createMockBackend({ autoStart: false });
        const res = m.versionIndex.search({ query: 'config.php', planId: 'plan-legacy' });
        expect(res.versionsWithoutIndex, `day ${day}`).toBeGreaterThan(0);
        expect(res.versionsScanned, `day ${day}`).toBeGreaterThan(0);
        m.stop();
      } finally {
        vi.useRealTimers();
      }
    }
  }, 60_000);

  it('globs and truncates at the limit', () => {
    const { idx } = setup();
    const res = idx.search({ glob: '**/*.php', limit: 10 });
    expect(res.totalMatches).toBe(10);
    expect(res.truncated).toBe(true);
    expect(res.groups.flatMap((g) => g.matches).every((mm) => mm.path.endsWith('.php'))).toBe(true);
    expect(idx.search({}).groups).toEqual([]);
  });
});

describe('mock version index · compare', () => {
  it('older version is always a; counters cover every change; pages filter by kind', () => {
    const { m, idx } = setup();
    const vs = versionsOf(m, 'plan-www');
    const newer = vs[0];
    const older = vs[5];
    if (!newer || !older) throw new Error('versions');
    const c = idx.compare({ a: newer.id, b: older.id, page: { offset: 0, limit: 500 } });
    expect(c.a.versionId).toBe(older.id);
    expect(c.comparable).toBe(true);
    expect(c.added + c.modified + c.removed).toBe(c.files.total);
    expect(c.added).toBeGreaterThan(0);
    expect(c.modified).toBeGreaterThan(0);
    expect(c.unchanged).toBeGreaterThan(0);
    const added = idx.compare({ a: older.id, b: newer.id, change: 'added', page: { offset: 0, limit: 5 } });
    expect(added.files.total).toBe(c.added);
    expect(added.files.items.length).toBeLessThanOrEqual(5);
    expect(added.files.items.every((d) => d.change === 'added' && d.sizeB !== undefined && d.sizeA === undefined)).toBe(true);
  });

  it('database versions compare their tables (rows and content)', () => {
    const { m, idx } = setup();
    const vs = versionsOf(m, 'plan-shop');
    const c = idx.compare({ a: vs[3]?.id ?? '', b: vs[0]?.id ?? '', page: { offset: 0, limit: 50 } });
    expect(c.tables.some((t) => t.change === 'modified' && t.contentChanged)).toBe(true);
    expect(c.tables.some((t) => t.change === undefined && !t.contentChanged)).toBe(true);
  });

  it('a side without index is not comparable', () => {
    const { m, idx } = setup();
    const vs = versionsOf(m, 'plan-api');
    const old = vs.at(-1);
    const c = idx.compare({ a: vs[0]?.id ?? '', b: old?.id ?? '', page: { offset: 0, limit: 50 } });
    expect(c.comparable).toBe(false);
    expect(c.files.items).toEqual([]);
  });
});

describe('mock version index · export', () => {
  it('renders a self-contained HTML page named after the task and the version', () => {
    const { m, idx } = setup();
    const v = versionsOf(m, 'plan-shop')[0];
    if (!v) throw new Error('version');
    const out = idx.exportHtml(v.id, NOW);
    expect(out.fileName).toMatch(/^informe-shop-mysql-.+\.html$/);
    expect(out.html.startsWith('<!DOCTYPE html>')).toBe(true);
    expect(out.html).toContain('orders');
    expect(out.html).not.toContain('<script');
  });
});
