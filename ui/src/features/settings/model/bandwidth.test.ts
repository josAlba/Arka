import { describe, expect, it } from 'vitest';
import type { BandwidthPolicyDto } from '@/bindings';
import {
  EVERY_DAY,
  MIN_BPS,
  WEEKDAYS,
  isUnlimited,
  limitsAt,
  normalizePolicy,
  parseRate,
  parseTime,
  rateText,
  strictest,
  toggleDay,
  validatePolicy,
  windowContains,
} from './bandwidth';

/** Monday 2026-11-30 + `day - 1` days, at h:m local time. */
function at(day: number, h: number, m = 0): Date {
  return new Date(2026, 10, 29 + day, h, m);
}

const office: BandwidthPolicyDto = {
  upload: null,
  download: null,
  windows: [{ days: WEEKDAYS, from: '08:00', to: '20:00', upload: 1_000_000, download: null }],
};

describe('bandwidth windows', () => {
  it('limit inside the window and on its exact edges', () => {
    expect(limitsAt(office, at(1, 7, 59)).upload).toBeNull();
    expect(limitsAt(office, at(1, 8, 0)).upload).toBe(1_000_000);
    expect(limitsAt(office, at(1, 19, 59)).upload).toBe(1_000_000);
    expect(limitsAt(office, at(1, 20, 0)).upload).toBeNull();
    // Saturday is not in the window.
    expect(limitsAt(office, at(6, 10, 0)).upload).toBeNull();
  });

  it('a window across midnight belongs to the day it starts', () => {
    const friday = { days: 1 << 4, from: '22:00', to: '06:00', upload: null, download: 2_000_000 };
    expect(windowContains(friday, at(5, 23, 0))).toBe(true);
    expect(windowContains(friday, at(6, 5, 59))).toBe(true);
    expect(windowContains(friday, at(6, 6, 0))).toBe(false);
    expect(windowContains(friday, at(6, 22, 30))).toBe(false);
    expect(windowContains(friday, at(5, 5, 0))).toBe(false);
  });

  it('outside the windows the base limits apply, and the first window wins', () => {
    const policy: BandwidthPolicyDto = {
      upload: 10_000_000,
      download: null,
      windows: [
        { days: EVERY_DAY, from: '09:00', to: '10:00', upload: 1_000_000, download: null },
        { days: EVERY_DAY, from: '09:00', to: '18:00', upload: 5_000_000, download: null },
      ],
    };
    expect(limitsAt(policy, at(2, 8, 0)).upload).toBe(10_000_000);
    expect(limitsAt(policy, at(2, 9, 30)).upload).toBe(1_000_000);
    expect(limitsAt(policy, at(2, 12, 0)).upload).toBe(5_000_000);
    expect(limitsAt(null, at(2, 12, 0))).toEqual({ upload: null, download: null });
  });

  it('the strictest limit wins', () => {
    expect(strictest({ upload: 2, download: null }, { upload: 5, download: 3 })).toEqual({ upload: 2, download: 3 });
  });
});

describe('bandwidth editing', () => {
  it('parses times and rates', () => {
    expect(parseTime('08:30')).toBe(510);
    expect(parseTime('24:00')).toBeNull();
    expect(parseTime('8:30')).toBeNull();
    expect(parseRate('1,5')).toBe(1_500_000);
    expect(parseRate('')).toBeNull();
    expect(parseRate('abc')).toBeNaN();
    expect(toggleDay(WEEKDAYS, 5)).toBe(0b011_1111);
  });

  it('accepts KB/s and MB/s in rates, with the 64 KB/s minimum', () => {
    expect(MIN_BPS).toBe(64_000);
    expect(parseRate('64 KB/s')).toBe(64_000);
    expect(parseRate('64 kb/s')).toBe(64_000);
    expect(parseRate('64KB/s')).toBe(64_000);
    expect(parseRate('1 MB/s')).toBe(1_000_000);
    expect(parseRate('0,5 MB/s')).toBe(500_000);
    expect(parseRate('64 KiB/s')).toBeNaN();
    expect(rateText(64_000, 'es')).toBe('64 KB/s');
    expect(rateText(1_000_000, 'es')).toBe('1 MB/s');
    expect(rateText(1_500_000, 'es')).toBe('1,5 MB/s');
    expect(rateText(64_000, 'en')).toBe('64 KB/s');
    expect(rateText(null, 'es')).toBe('');
    expect(parseRate('2 GB/s')).toBe(2_000_000_000);
    expect(parseRate('500 B/s')).toBe(500);
  });

  it('reads back exactly the rate it shows (also ≥ 1 GB/s and odd values)', () => {
    const rates = [500, 64_000, 64_123, 1_000_000, 1_234_000, 1_234_567, 999_999_999, 1_000_000_000, 1_234_567_891, 12_500_000_000];
    for (const locale of ['es', 'en']) {
      for (const bps of rates) expect(parseRate(rateText(bps, locale))).toBe(bps);
    }
    expect(rateText(1_234_000, 'es')).toBe('1,234 MB/s');
    expect(rateText(1_000_000_000, 'es')).toBe('1 GB/s');
    expect(rateText(12_500_000_000, 'en')).toBe('12.5 GB/s');
  });

  it('validates like the domain', () => {
    expect(validatePolicy(office)).toEqual([]);
    expect(validatePolicy({ upload: 1000 })).toEqual([{ field: 'upload', error: 'rate' }]);
    expect(validatePolicy({ upload: 64_000 })).toEqual([]);
    expect(validatePolicy({ upload: 63_999 })).toEqual([{ field: 'upload', error: 'rate' }]);
    const bad: BandwidthPolicyDto = { windows: [{ days: 0, from: '09:00', to: '09:00', upload: 1_000_000, download: null }] };
    expect(validatePolicy(bad).map((e) => e.error).sort()).toEqual(['days', 'same']);
    const many: BandwidthPolicyDto = { windows: Array.from({ length: 17 }, () => ({ days: 1, from: '01:00', to: '02:00', upload: null, download: null })) };
    expect(validatePolicy(many)).toContainEqual({ field: 'windows', error: 'tooMany' });
  });

  it('a policy without any rate is no policy', () => {
    expect(isUnlimited({ upload: null, windows: [{ days: 1, from: '01:00', to: '02:00', upload: null, download: null }] })).toBe(true);
    expect(normalizePolicy({ windows: [] })).toBeNull();
    expect(normalizePolicy(office)).not.toBeNull();
  });
});
