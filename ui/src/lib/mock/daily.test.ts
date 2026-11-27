import { describe, expect, it } from 'vitest';
import { THIS_MAC_DESTINATION } from '../contracts-destinations';
import { MockDaily, overLimit } from './daily';
import { MockEngine } from './engine';
import { createRandom } from './random';
import { buildBaseWorld } from './scenario';

const T0 = Date.parse('2026-11-26T12:00:00Z');

function setup(battery = false) {
  const world = buildBaseWorld(T0);
  const engine = new MockEngine(world, { random: createRandom(1), autoEveryMs: 0 }, T0);
  const keys: string[][][] = [];
  return { engine, keys, daily: new MockDaily(engine, (k) => keys.push(k), battery) };
}

describe('MockDaily', () => {
  it('finds overlaps beyond a limit', () => {
    const out = overLimit(
      [
        { start: 0, end: 30, planId: 'a' },
        { start: 10, end: 40, planId: 'b' },
        { start: 40, end: 50, planId: 'c' },
      ],
      1,
    );
    expect(out).toEqual([{ start: 10, end: 30, planIds: ['a', 'b'] }]);
  });

  it('defers and asks on battery', () => {
    const { daily, engine } = setup(true);
    const plan = engine.listPlans(T0).find((p) => p.enabled && p.schedule.kind !== 'manual');
    if (!plan) throw new Error('no plan');
    expect(daily.check(plan.id).unmet).toBe('onBattery');
    expect(daily.deferred(T0).length).toBeGreaterThan(0);
    const { daily: ac } = setup(false);
    expect(ac.check(plan.id).met).toBe(true);
    expect(ac.deferred(T0)).toEqual([]);
  });

  it('builds a calendar, a report and an SSH preview from the engine', () => {
    const { daily } = setup();
    const from = new Date(T0 - 2 * 86_400_000).toISOString();
    const to = new Date(T0 + 5 * 86_400_000).toISOString();
    const calendar = daily.calendar(from, to, T0);
    expect(calendar.plans.length).toBeGreaterThan(0);
    expect(calendar.blocks.some((b) => b.kind === 'scheduled')).toBe(true);
    expect(calendar.bands.some((b) => b.kind === 'verification')).toBe(true);
    const report = daily.report({}, T0);
    expect(report.plans).toBeGreaterThan(0);
    const ssh = daily.sshPreview();
    expect(ssh.hosts.some((h) => h.status === 'existsByName')).toBe(true);
    expect(ssh.skipped.map((s) => s.reason)).toContain('wildcard');
  });

  it('puts «Al conectarlo» tasks in their lane and overlaps copies to the same destination', () => {
    const world = buildBaseWorld(T0);
    const engine = new MockEngine(world, { random: createRandom(1), autoEveryMs: 0 }, T0);
    const [a, b, c] = engine.listPlans(T0).filter((p) => p.schedule.kind !== 'manual');
    if (!a || !b || !c) throw new Error('the scenario needs three scheduled plans');
    const usb = 'usb-1';
    const daily = new MockDaily(engine, () => undefined, false, (plans) =>
      plans.map((p) => {
        if (p.id === c.id) return { ...p, schedule: { kind: 'whenConnected', minIntervalHours: 12 } };
        if (p.id === a.id || p.id === b.id) {
          // Same hour for both: their copies to the pen drive overlap.
          return { ...p, schedule: { kind: 'cron', expression: '0 3 * * *' }, targets: [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' }, { destinationId: usb, role: 'copy' }] };
        }
        return p;
      }),
    );
    const calendar = daily.calendar(new Date(T0).toISOString(), new Date(T0 + 2 * 86_400_000).toISOString(), T0);
    const lane = calendar.plans.find((p) => p.planId === c.id);
    expect(lane?.lane).toBe('onConnect');
    expect(lane?.retime).toBe('none');
    expect(calendar.blocks.some((x) => x.planId === c.id)).toBe(false);
    const same = calendar.overlaps.filter((o) => o.kind === 'destination');
    expect(same.length).toBeGreaterThan(0);
    expect(same.every((o) => o.destination === usb)).toBe(true);
  });

  it('validates e-mail and scripts like the backend', () => {
    const { daily, engine } = setup();
    expect(() => daily.testEmail()).toThrow('not_found');
    daily.update({ email: { host: 'smtp.x.com', port: 587, security: 'starttls', from: 'a@x.com', to: ['b@x.com'] } });
    expect(daily.testEmail()).toEqual(['b@x.com']);
    const server = engine.listServers().find((s) => s.accesses.some((a) => a === 'sftp'));
    if (!server) throw new Error('no sftp server');
    expect(() => daily.testHook({ serverId: server.id, stage: 'before', hook: { program: 'x', args: ['--password=S3cret'], onFailure: 'abortRun' } })).toThrow('hook_secret');
    expect(() => daily.testHook({ serverId: server.id, stage: 'before', hook: { program: 'x', args: ['{outcome}'], onFailure: 'abortRun' } })).toThrow('invalid_hook');
    const ok = daily.testHook({ serverId: server.id, stage: 'after', hook: { program: 'echo', args: ['{outcome}'], onFailure: 'abortRun' }, planName: 'shop' });
    expect(ok.ok).toBe(true);
    expect(ok.output).toContain('succeeded');
  });
});
