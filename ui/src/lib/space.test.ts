import { describe, expect, it } from 'vitest';
import { DEFAULT_SPACE_POLICY } from './contracts-alerts';
import { freePermille, isAlarm, levelOf, permilleText, thresholdMark, usedFraction, worstPath } from './space';

const GB = 1_000_000_000;

describe('space helpers', () => {
  it('levels follow the default thresholds (10 % or 5 GB, 5 % or 1 GB)', () => {
    expect(levelOf(DEFAULT_SPACE_POLICY, 50 * GB, 100 * GB)).toBe('ok');
    expect(levelOf(DEFAULT_SPACE_POLICY, 9 * GB, 100 * GB)).toBe('low');
    expect(levelOf(DEFAULT_SPACE_POLICY, 4 * GB, 100 * GB)).toBe('critical');
    expect(levelOf(DEFAULT_SPACE_POLICY, 3 * GB)).toBe('low');
    expect(levelOf(DEFAULT_SPACE_POLICY, 0.5 * GB)).toBe('critical');
  });

  it('the bar marks where the low threshold is crossed', () => {
    expect(thresholdMark(DEFAULT_SPACE_POLICY, 100 * GB)).toBeCloseTo(0.9);
    // 20 GB volume: 5 GB is the stricter rule (25 %).
    expect(thresholdMark(DEFAULT_SPACE_POLICY, 20 * GB)).toBeCloseTo(0.75);
    expect(thresholdMark(DEFAULT_SPACE_POLICY, undefined)).toBeUndefined();
    expect(usedFraction({ total: 80 * GB, free: 20 * GB })).toBeCloseTo(0.75);
    expect(usedFraction({ free: 20 * GB })).toBeUndefined();
  });

  it('percent texts and the worst path', () => {
    expect(freePermille(3.1 * GB, 80 * GB)).toBe(38);
    expect(permilleText(38, 'es-ES')).toBe('3,8 %');
    expect(permilleText(120, 'es-ES')).toBe('12 %');
    const worst = worstPath({
      paths: [
        { path: '/', level: 'low', freePermille: 80 },
        { path: '/var', level: 'critical', freePermille: 30 },
        { path: '~', level: 'ok' },
      ],
    });
    expect(worst?.path).toBe('/var');
    expect(isAlarm('ok')).toBe(false);
    expect(isAlarm('critical')).toBe(true);
  });
});
