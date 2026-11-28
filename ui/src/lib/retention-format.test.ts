import { describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import { describeRetention, presetOf, RETENTION_PRESETS, validateRetention } from './retention-format';

const t = i18n.getFixedT('es');

describe('retention presets (SDD §7.3)', () => {
  it('matches the table', () => {
    expect(RETENTION_PRESETS.basic).toEqual({ keepLast: 7, minKeep: 1 });
    expect(RETENTION_PRESETS.recommended.gfs).toEqual({ daily: 7, weekly: 4, monthly: 6, yearly: 1 });
    expect(RETENTION_PRESETS.limited).toEqual({ keepLast: 5, maxTotalBytes: 20e9, minKeep: 1 });
    expect(RETENTION_PRESETS.all).toEqual({ minKeep: 1 });
  });
  it('recognises a preset or says custom', () => {
    expect(presetOf({ keepLast: 7, minKeep: 1 })).toBe('basic');
    expect(presetOf({ keepLast: 7, minKeep: 2 })).toBe('custom');
  });
  it('reads as a sentence', () => {
    expect(describeRetention({ keepLast: 7, minKeep: 1 }, t, 'es')).toBe('Últimas 7 copias');
    expect(describeRetention({ keepLast: 5, maxTotalBytes: 20e9, minKeep: 1 }, t, 'es')).toBe('Últimas 5 copias + máximo 20 GB');
    expect(describeRetention({ minKeep: 1 }, t, 'es')).toBe('Conservar todo');
  });
  it('validates the custom editor', () => {
    expect(validateRetention({ keepLast: 0, minKeep: 1 })).toEqual(['keepLast']);
    expect(validateRetention({ gfs: { daily: 0, weekly: 0, monthly: 0, yearly: 0 }, minKeep: 0 })).toEqual(['gfs', 'minKeep']);
    expect(validateRetention({ keepWithinDays: 30, maxTotalBytes: 0, minKeep: 1 })).toEqual(['maxTotal']);
    expect(validateRetention(RETENTION_PRESETS.recommended)).toEqual([]);
  });
});
