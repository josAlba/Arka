import { describe, expect, it } from 'vitest';
import type { LineState } from '@/lib/contracts';
import { identityTones } from '@/design-system/identity';
import { AGGREGATE_PRIORITY, aggregateLineState, heartbeatDelayS, LINE_VISUALS, lineColor, lineVisual } from './lineStates';

const ALL: LineState[] = ['copying', 'restoring', 'healthy', 'pending', 'warning', 'error', 'offline', 'disabled'];
const tones = identityTones(255, 'dark');

describe('line state mapping (SDD §14.3: identity colour + tonality of the state)', () => {
  it('covers the 8 states, each with an icon (never colour alone)', () => {
    expect(Object.keys(LINE_VISUALS).sort()).toEqual([...ALL].sort());
    for (const s of ALL) expect(lineVisual(s).icon).toBeTruthy();
  });

  it('copying: vivid 3 px with glow and particles; static stripes when reduced', () => {
    expect(lineVisual('copying')).toMatchObject({ stroke: 'vivid', width: 3, glow: true, animation: 'flow', reducedAnimation: 'static-stripes' });
    expect(lineColor('copying', tones)).toBe(tones.vivid);
  });

  it('restoring: vivid with reversed particles and the ⟲ badge', () => {
    expect(lineVisual('restoring')).toMatchObject({ stroke: 'vivid', width: 3, glow: true, animation: 'reverse-flow', badge: 'restore' });
  });

  it('healthy: base, solid, with the heartbeat flash', () => {
    expect(lineVisual('healthy')).toMatchObject({ stroke: 'base', width: 2, animation: 'heartbeat', glow: false });
    expect(lineVisual('healthy').dash).toBeUndefined();
  });

  it('pending: base dashes that drift', () => {
    expect(lineVisual('pending')).toMatchObject({ stroke: 'base', animation: 'dash-drift' });
    expect(lineVisual('pending').dash).toBeDefined();
  });

  it('warning: muted with the amber ⚠ badge pulsing', () => {
    expect(lineVisual('warning')).toMatchObject({ stroke: 'muted', badge: 'warn', animation: 'badge-pulse', tone: 'warn' });
    expect(lineColor('warning', tones)).toBe(tones.muted);
  });

  it('error: muted, cut at the centre, ✕ badge, single shake', () => {
    expect(lineVisual('error')).toMatchObject({ stroke: 'muted', cut: true, badge: 'cut', animation: 'cut-shake' });
  });

  it('offline: faint long dashes, ⦸ badge and a dimmed server', () => {
    expect(lineVisual('offline')).toMatchObject({ stroke: 'faint', badge: 'offline', dimServer: true, animation: 'none' });
    expect(lineVisual('offline').dash).toBe('12 8');
    expect(lineColor('offline', tones)).toBe(tones.faint);
  });

  it('disabled: grey dotted line and the node at 50 % — the only grey', () => {
    expect(lineVisual('disabled')).toMatchObject({ stroke: 'off', nodeOpacity: 0.5, animation: 'none' });
    expect(lineColor('disabled', tones)).toBe('var(--line-off)');
    for (const s of ALL.filter((x) => x !== 'disabled')) expect(lineColor(s, tones)).not.toBe('var(--line-off)');
  });

  it('red and amber never paint a line', () => {
    for (const s of ALL) {
      expect(lineColor(s, tones)).not.toMatch(/line-err|line-warn/);
    }
  });

  it('only moving lines glow (filter) and nothing loops in reduced motion', () => {
    for (const s of ALL) {
      expect(lineVisual(s).glow).toBe(s === 'copying' || s === 'restoring');
      expect(['static-stripes', 'none']).toContain(lineVisual(s).reducedAnimation);
    }
  });
});

describe('aggregation of a collapsed server', () => {
  it('follows copying > error > warning > healthy > disabled', () => {
    expect(aggregateLineState(['healthy', 'copying', 'error'])).toBe('copying');
    expect(aggregateLineState(['healthy', 'error', 'warning'])).toBe('error');
    expect(aggregateLineState(['healthy', 'warning'])).toBe('warning');
    expect(aggregateLineState(['disabled', 'healthy'])).toBe('healthy');
    expect(aggregateLineState(['disabled', 'disabled'])).toBe('disabled');
  });

  it('places offline after error and pending between warning and healthy', () => {
    expect(aggregateLineState(['offline', 'warning'])).toBe('offline');
    expect(aggregateLineState(['error', 'offline'])).toBe('error');
    expect(aggregateLineState(['pending', 'healthy'])).toBe('pending');
    expect(aggregateLineState(['pending', 'warning'])).toBe('warning');
    expect(AGGREGATE_PRIORITY).toHaveLength(8);
    expect(aggregateLineState(['copying', 'restoring'])).toBe('restoring');
  });

  it('an empty server aggregates to disabled', () => {
    expect(aggregateLineState([])).toBe('disabled');
  });
});

describe('heartbeat stagger', () => {
  it('is deterministic, negative and within one period', () => {
    const a = heartbeatDelayS('l:plan-a', 6, 0.83);
    expect(heartbeatDelayS('l:plan-a', 6, 0.83)).toBe(a);
    expect(a).toBeLessThanOrEqual(0);
    expect(a).toBeGreaterThan(-6);
    expect(heartbeatDelayS('l:plan-b', 6, 0.83)).not.toBe(a);
  });
});
