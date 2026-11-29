import { describe, expect, it } from 'vitest';
import { MockDrill } from './drill';
import { buildBaseWorld } from './scenario';

const T0 = Date.parse('2026-11-26T12:00:00Z');

function setup(seed = true) {
  const world = buildBaseWorld(T0);
  const keys: string[][][] = [];
  const drill = new MockDrill(world, (k) => keys.push(k), T0, seed);
  return { world, drill, keys };
}

function availableVersion(world: ReturnType<typeof buildBaseWorld>) {
  for (const p of world.plans) {
    const v = p.versions.find((x) => x.status === 'available');
    if (v) return { plan: p, version: v };
  }
  throw new Error('no available version');
}

/** Runs the simulated drill to its end. */
function runToEnd(drill: MockDrill, from: number): number {
  let t = from;
  for (let i = 0; i < 200 && drill.status().drills.length > 0; i++) {
    t += 250;
    drill.tick(t);
  }
  return t;
}

describe('MockDrill', () => {
  it('seeds a history: most tasks tested, one failure', () => {
    const { drill, world } = setup();
    const all = world.plans.flatMap((p) => p.versions);
    const decorated = drill.decorate(all).filter((v) => v.drill);
    expect(decorated.length).toBeGreaterThan(0);
    expect(decorated.some((v) => v.drill?.outcome === 'failed')).toBe(true);
    expect(drill.report(T0 - 30 * 86_400_000, T0).passed).toBeGreaterThan(0);
  });

  it('runs "Probar restauración" through its phases and records a pass', () => {
    const { drill, world, keys } = setup(false);
    const { version } = availableVersion(world);
    const id = drill.start(version.id, T0);
    expect(drill.start(version.id, T0)).toBe(id);
    expect(drill.status().drills[0]?.phase).toBe('queued');
    drill.tick(T0 + 100);
    expect(drill.status().drills[0]?.phase).toBe('fetching');
    runToEnd(drill, T0 + 100);
    expect(drill.status().drills).toEqual([]);
    const [v] = drill.decorate([version]);
    expect(v?.drill?.outcome).toBe('passed');
    expect(keys.some((k) => k.some((key) => key[0] === 'versions'))).toBe(true);
  });

  it('a damaged version fails (and raises the alert); a locked one is skipped', () => {
    const { drill, world } = setup(false);
    const { version } = availableVersion(world);
    version.status = 'corrupt';
    const failures: string[] = [];
    drill.onFailed = (d) => failures.push(d.versionId);
    drill.start(version.id, T0);
    runToEnd(drill, T0);
    expect(drill.decorate([version])[0]?.drill?.outcome).toBe('failed');
    expect(failures).toEqual([version.id]);

    version.status = 'available';
    drill.locked.add(version.id);
    drill.start(version.id, T0 + 60_000);
    runToEnd(drill, T0 + 60_000);
    const last = drill.decorate([version])[0]?.drill;
    expect(last?.outcome).toBe('skipped');
    expect(last?.reason).toBe('destinationLocked');
    expect(failures).toHaveLength(1);
  });

  it('cancels, validates the settings and never uses the source as test server', () => {
    const { drill, world } = setup(false);
    const { version, plan } = availableVersion(world);
    const id = drill.start(version.id, T0);
    drill.cancel(id);
    expect(drill.status().drills).toEqual([]);
    expect(() => drill.updateSettings({ enabled: true, everyDays: 0 })).toThrow();
    drill.updateSettings({ enabled: true, everyDays: 14 });
    expect(drill.settings(T0).everyDays).toBe(14);
    expect(() => drill.setPlan({ planId: plan.resource.id, cadence: { mode: 'inherit' }, testServer: { mode: 'server', serverId: plan.resource.serverId } })).toThrow();
    drill.setPlan({ planId: plan.resource.id, cadence: { mode: 'off' }, testServer: { mode: 'inherit' } });
    const row = drill.settings(T0).plans.find((p) => p.planId === plan.resource.id);
    expect(row?.effectiveEveryDays).toBeUndefined();
  });
});
