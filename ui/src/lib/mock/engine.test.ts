import { describe, expect, it } from 'vitest';
import type { RunStateEvent } from '../contracts';
import { EngineError, MockEngine, PHASES, phaseAt } from './engine';
import { createRandom } from './random';
import { buildBaseWorld } from './scenario';
import { availableVersions, deriveLineState, MINUTE } from './world';

const T0 = Date.parse('2026-11-26T12:00:00Z');

function setup(overrides: Partial<ConstructorParameters<typeof MockEngine>[1]> = {}) {
  const world = buildBaseWorld(T0);
  const engine = new MockEngine(world, { random: createRandom(1), autoEveryMs: 0, minRunMs: 10_000, maxRunMs: 10_000, ...overrides }, T0);
  const states: RunStateEvent[] = [];
  engine.runState.on((e) => states.push(e));
  return { world, engine, states };
}

function runFor(engine: MockEngine, from: number, ms: number, step = 100): number {
  let t = from;
  for (let elapsed = 0; elapsed < ms; elapsed += step) {
    t += step;
    engine.tick(t);
  }
  return t;
}

describe('phases', () => {
  it('shares sum to 1 and map fractions to the pipeline order', () => {
    expect(PHASES.reduce((s, [, share]) => s + share, 0)).toBeCloseTo(1);
    expect(phaseAt(0)).toBe('preparing');
    expect(phaseAt(0.3)).toBe('extracting');
    expect(phaseAt(0.7)).toBe('compressing');
    expect(phaseAt(0.99)).toBe('cleanup');
  });
});

describe('MockEngine', () => {
  it('walks a run through every phase in order and finishes with a new version', () => {
    const { world, engine, states } = setup();
    const plan = world.plans.find((p) => p.resource.id === 'plan-www');
    const before = plan ? availableVersions(plan) : [];
    const oldestUnpinned = before.filter((v) => !v.pinned).at(-1)?.id;
    const pinned = before.find((v) => v.pinned)?.id;
    const progress: string[] = [];
    engine.progress.on((p) => {
      const phase = p[0]?.phase;
      if (phase && progress.at(-1) !== phase) progress.push(phase);
    });

    engine.startRun('plan-www', 'manual', T0, { fail: false });
    runFor(engine, T0, 14_000);

    expect(progress).toEqual(PHASES.map(([p]) => p));
    expect(states.at(-1)?.state).toBe('succeeded');
    const after = plan ? availableVersions(plan) : [];
    expect(after[0]?.id).not.toBe(before[0]?.id);
    // Retention keep-last 7 (SDD §7.2): the 7 newest + every protected one survive;
    // the oldest unprotected one became a ghost.
    const newest7 = new Set(after.slice(0, 7).map((v) => v.id));
    const extraPinned = after.filter((v) => v.pinned && !newest7.has(v.id)).length;
    expect(after).toHaveLength(7 + extraPinned);
    expect(plan?.versions.find((v) => v.id === oldestUnpinned)?.status).toBe('deleted');
    expect(plan?.versions.find((v) => v.id === pinned)?.status).toBe('available');
    expect(plan?.resource.lastRun?.outcome).toBe('succeeded');
    expect(engine.activeProgress()).toHaveLength(0);
  });

  it('reports a growing progress with throughput while data moves', () => {
    const { engine } = setup();
    engine.startRun('plan-www', 'manual', T0, { fail: false });
    runFor(engine, T0, 3_000);
    const p = engine.activeProgress()[0];
    expect(p?.phase).toBe('extracting');
    expect(p?.bytesDone).toBeGreaterThan(0);
    expect(p?.throughputBps).toBeGreaterThan(0);
    expect(p?.etaS).toBeGreaterThan(0);
  });

  it('cancels a run: cancelling → cancelled, no version, no retention', () => {
    const { world, engine, states } = setup();
    const plan = world.plans.find((p) => p.resource.id === 'plan-www');
    const versionsBefore = plan?.versions.length;
    const runId = engine.startRun('plan-www', 'manual', T0, { fail: false });
    const t = runFor(engine, T0, 2_000);
    engine.cancelRun(runId, t);
    expect(states.at(-1)?.state).toBe('cancelling');
    runFor(engine, t, 1_000);
    expect(states.at(-1)?.state).toBe('cancelled');
    expect(plan?.versions.length).toBe(versionsBefore);
    expect(engine.activeProgress()).toHaveLength(0);
  });

  it('a failing run marks the plan in error and keeps every version', () => {
    const { world, engine, states } = setup();
    const plan = world.plans.find((p) => p.resource.id === 'plan-shop');
    const before = plan ? availableVersions(plan).length : 0;
    engine.startRun('plan-shop', 'manual', T0, { fail: true });
    runFor(engine, T0, 8_000);
    expect(states.at(-1)?.state).toBe('failed');
    expect(plan?.resource.lastRun?.outcome).toBe('failed');
    expect(plan ? availableVersions(plan).length : -1).toBe(before);
    expect(engine.schematic(T0 + 8_000).resources.find((r) => r.id === 'plan-shop')?.lineState).toBe('error');
  });

  it('refuses disabled plans, offline servers and double runs', () => {
    const { engine } = setup();
    expect(() => engine.startRun('plan-legacy', 'manual', T0)).toThrow(EngineError);
    expect(() => engine.startRun('plan-crm', 'manual', T0)).toThrow('server_offline');
    engine.startRun('plan-www', 'manual', T0);
    expect(() => engine.startRun('plan-www', 'manual', T0)).toThrow('already_running');
  });

  it('pins and refuses to pin deleted versions', () => {
    const { world, engine } = setup();
    const plan = world.plans.find((p) => p.resource.id === 'plan-www');
    const available = plan?.versions.find((v) => v.status === 'available');
    const deleted = plan?.versions.find((v) => v.status === 'deleted');
    if (!available || !deleted) throw new Error('fixture');
    engine.pinVersion(available.id, true);
    expect(available.pinned).toBe(true);
    expect(() => engine.pinVersion(deleted.id, true)).toThrow('version_deleted');
  });
});

describe('scenario line states', () => {
  it('matches the brief', () => {
    const { engine } = setup();
    engine.startRun('plan-shop', 'scheduled', T0, { fraction: 0.3 });
    const s = engine.schematic(T0);
    const state = (id: string) => s.resources.find((r) => r.id === id)?.lineState;
    expect(state('plan-shop')).toBe('copying');
    expect(state('plan-www')).toBe('healthy');
    expect(state('plan-api')).toBe('pending');
    expect(state('plan-crm')).toBe('error');
    expect(state('plan-legacy')).toBe('disabled');
    expect(state('plan-media')).toBe('warning');
    expect(s.servers.find((x) => x.id === 'srv-crm-db')?.health).toBe('offline');
  });

  it('offline wins over healthy when the last copy did not fail', () => {
    const world = buildBaseWorld(T0);
    const plan = world.plans.find((p) => p.resource.id === 'plan-crm');
    const server = world.servers.find((s) => s.id === 'srv-crm-db');
    if (!plan || !server) throw new Error('fixture');
    plan.resource.lastRun = { at: new Date(T0 - 10 * MINUTE).toISOString(), outcome: 'succeeded', durationMs: 1 };
    expect(deriveLineState(plan, server, false, T0)).toBe('offline');
  });
});
