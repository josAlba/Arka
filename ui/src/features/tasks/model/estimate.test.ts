import { describe, expect, it } from 'vitest';
import { suggestedTimeoutMinutes } from './estimate';

describe('suggested timeout', () => {
  it('keeps the one-hour floor without an estimate or for fast copies', () => {
    expect(suggestedTimeoutMinutes(undefined)).toBe(60);
    expect(suggestedTimeoutMinutes(0)).toBe(60);
    expect(suggestedTimeoutMinutes(Number.NaN)).toBe(60);
    expect(suggestedTimeoutMinutes(10 * 60)).toBe(60);
  });

  it('proposes three times the estimate, rounded up to whole minutes', () => {
    expect(suggestedTimeoutMinutes(30 * 60)).toBe(90);
    expect(suggestedTimeoutMinutes(60 * 60)).toBe(180);
    expect(suggestedTimeoutMinutes(61)).toBe(60);
    expect(suggestedTimeoutMinutes(61 * 60)).toBe(183);
  });

  it('never exceeds the one-day limit of the field', () => {
    expect(suggestedTimeoutMinutes(24 * 60 * 60)).toBe(1440);
    expect(suggestedTimeoutMinutes(1e9)).toBe(1440);
  });
});
