import { describe, expect, it } from 'vitest';
import type { RestoreStateEvent } from '../contracts';
import { createMockBackend } from './index';
import { inSubset } from './restore';

function setup() {
  const backend = createMockBackend({ autoStart: false, engine: { autoEveryMs: 0 } });
  let now = Date.now();
  const tick = (ms: number) => {
    for (let t = 0; t < ms; t += 100) {
      now += 100;
      backend.engine.tick(now);
      backend.restores.tick(now, 100);
    }
  };
  return { backend, tick, now: () => now };
}

describe('mock restores', () => {
  it('the lanes of a server: the database first, each with its picked version', () => {
    const { backend, now } = setup();
    const plan = backend.restores.plan('srv-web-01', undefined, now());
    expect(plan.lanes.map((l) => l.title)).toEqual(['shop', '/var/www']);
    for (const lane of plan.lanes) expect(lane.selectedVersionId).toBe(lane.versions.at(-1)?.id);
  });

  it('contents: the tables of a dump and one folder at a time', () => {
    const { backend, now } = setup();
    const [shop, www] = backend.restores.plan('srv-web-01', undefined, now()).lanes;
    const tables = backend.restores.contents(shop?.selectedVersionId ?? '', undefined);
    expect(tables.tables.length).toBe(42);
    const root = backend.restores.contents(www?.selectedVersionId ?? '', '');
    expect(root.entries.map((e) => e.name)).toEqual(['blog', 'shop']);
    const shopDir = backend.restores.contents(www?.selectedVersionId ?? '', 'shop');
    expect(shopDir.entries.every((e) => e.path.startsWith('shop/'))).toBe(true);
  });

  it('preview: conflicts at the original path, confirmation and overlapping targets', () => {
    const { backend, now } = setup();
    const [shop, www] = backend.restores.plan('srv-web-01', undefined, now()).lanes;
    const files = { versionId: www?.selectedVersionId ?? '', target: { kind: 'serverFiles' as const, serverId: 'srv-web-01', access: 'sftp' as const, root: '/var/www', conflict: 'overwrite' as const, subset: [] } };
    const db = { versionId: shop?.selectedVersionId ?? '', target: { kind: 'database' as const, serverId: 'srv-web-01', access: 'mysql' as const, database: 'shop', mode: 'replaceExisting' as const } };
    const p = backend.restores.preview({ items: [db, files], safetyBackup: true });
    expect(p.items[0]?.problemKey).toBe('errors.validation.restoreNotConfirmed');
    expect(p.items[1]).toMatchObject({ destructive: true, safetyPlanId: 'plan-www' });
    expect(p.items[1]?.conflicts).toBeGreaterThan(1000);
    const ok = backend.restores.preview({ items: [{ ...db, target: { ...db.target, confirmedName: 'shop' } }, files], safetyBackup: true });
    expect(ok.items[0]).toMatchObject({ databaseExists: true, writes: 42, destructive: true });
    expect(ok.safetyBackup).toBe(true);
    expect(backend.restores.preview({ items: [files, files], safetyBackup: false }).problemKey).toBe('errors.validation.overlappingRestoreTargets');
  });

  it('a target that a job in progress writes is refused until the job ends', () => {
    const { backend, tick, now } = setup();
    const [shop] = backend.restores.plan('srv-web-01', undefined, now()).lanes;
    const item = { versionId: shop?.selectedVersionId ?? '', target: { kind: 'database' as const, serverId: 'srv-web-01', access: 'mysql' as const, database: 'shop_copia', mode: 'createNew' as const } };
    backend.restores.start({ items: [item], safetyBackup: false }, now());
    expect(backend.restores.preview({ items: [item], safetyBackup: false }).items[0]?.problemKey).toBe('errors.conflict.restoreTargetBusy');
    expect(() => backend.restores.start({ items: [item], safetyBackup: false }, now())).toThrow('restore_target_busy');
    tick(120_000);
    expect(backend.restores.preview({ items: [item], safetyBackup: false }).items[0]?.problemKey).not.toBe('errors.conflict.restoreTargetBusy');
  });

  it('a job walks its items through the phases, with the safety backup, and can be undone', () => {
    const { backend, tick, now } = setup();
    const events: RestoreStateEvent[] = [];
    backend.restores.state.on((e) => events.push(e));
    const [shop] = backend.restores.plan('srv-web-01', undefined, now()).lanes;
    const id = backend.restores.start(
      { items: [{ versionId: shop?.selectedVersionId ?? '', target: { kind: 'database', serverId: 'srv-web-01', access: 'mysql', database: 'shop', mode: 'replaceExisting', confirmedName: 'shop' } }], safetyBackup: true },
      now(),
    );
    tick(1_500);
    expect(backend.restores.detail(id, now()).items[0]?.phase).toBe('safetyBackup');
    tick(120_000);
    const d = backend.restores.detail(id, now());
    expect(d.summary.state).toBe('succeeded');
    expect(d.items[0]?.phases.map((p) => p.phase)).toEqual(['preparing', 'safetyBackup', 'fetching', 'verifying', 'restoring', 'validating', 'cleanup']);
    expect(d.safetyBackup.versionIds).toHaveLength(1);
    // The safety version is protected and is now a point of the lane ("Deshacer").
    const lane = backend.restores.plan('srv-web-01', undefined, now()).lanes[0];
    expect(lane?.versions.find((v) => v.id === d.safetyBackup.versionIds[0])?.pinned).toBe(true);
    expect(events.at(-1)).toEqual({ restoreId: id, state: 'succeeded' });
    expect(backend.restores.list({}, { offset: 0, limit: 50 }).items[0]?.id).toBe(id);
  });

  it('cancelling stops the item and skips the pending ones', () => {
    const { backend, tick, now } = setup();
    const [shop, www] = backend.restores.plan('srv-web-01', undefined, now()).lanes;
    const id = backend.restores.start(
      {
        items: [
          { versionId: shop?.selectedVersionId ?? '', target: { kind: 'database', serverId: 'srv-web-01', database: 'shop_copia', mode: 'createNew' } },
          { versionId: www?.selectedVersionId ?? '', target: { kind: 'localFolder', path: '/Users/ana/R', conflict: 'keepBoth', subset: [] } },
        ],
        safetyBackup: true,
      },
      now(),
    );
    tick(2_000);
    backend.restores.cancel(id, now());
    tick(1_000);
    const d = backend.restores.detail(id, now());
    expect(d.summary.state).toBe('cancelled');
    expect(d.items.map((i) => i.state).sort()).toEqual(['cancelled', 'cancelled']);
  });

  it('subset: an entry is restored when it or one of its folders is listed', () => {
    expect(inSubset('shop/app/x.php', [])).toBe(true);
    expect(inSubset('shop/app/x.php', ['shop'])).toBe(true);
    expect(inSubset('shop/app/x.php', ['shop/public'])).toBe(false);
  });
});
