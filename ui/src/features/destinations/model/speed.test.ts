import type { TFunction } from 'i18next';
import { describe, expect, it } from 'vitest';
import { estimateText, mbps, percent, speedTooltip, tierDensity, tierStroke, TIER_STROKE_PX } from './speed';

// A tiny `t` that echoes the key and its values (`as`: a test double of i18next's typed t).
const t = ((key: string, o?: Record<string, unknown>) => (o ? `${key}${JSON.stringify(o)}` : key)) as unknown as TFunction<'destinations'>;

describe('speed of a destination', () => {
  it('line thickness and particles by tier (SDD §6.11.1)', () => {
    expect(Object.values(TIER_STROKE_PX)).toEqual([1.25, 1.75, 2.25, 2.75, 3.25]);
    expect(tierStroke(undefined)).toBe(2.25);
    expect(tierStroke('lightning')).toBe(3.25);
    expect(tierDensity('turtle')).toBeLessThan(tierDensity('normal'));
    expect(tierDensity('lightning')).toBeGreaterThan(tierDensity('fast'));
    expect(tierDensity(undefined)).toBe(1);
  });

  it('units', () => {
    expect(mbps(184_400_000)).toBe(184);
    expect(mbps(3_400_000)).toBe(3.4);
    expect(mbps(undefined)).toBeUndefined();
    expect(percent(993)).toBe(99);
  });

  it('tooltip and estimates', () => {
    expect(speedTooltip(t, { samples: 0, degraded: false }, undefined)).toBe('speed.unmeasuredTooltip');
    const text = speedTooltip(t, { tier: 'fast', writeBps: 184e6, readBps: 212e6, availabilityPermille: 990, samples: 10, degraded: false }, 'hace 2 h');
    expect(text.split(' · ')).toHaveLength(5);
    expect(text).toContain('speed.tier.fast');
    expect(estimateText(t, 240, false)).toBe('speed.estimate.minutes{"count":4}');
    expect(estimateText(t, 20, true)).toContain('speed.estimate.approximate');
    expect(estimateText(t, 7_200, false)).toBe('speed.estimate.hours{"count":2}');
  });
});
