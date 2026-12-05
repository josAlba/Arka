import { describe, expect, it } from 'vitest';
import { dateTimeFormat, formatBytes, formatDuration, formatRelative, formatThroughput, numberFormat, splitBytes } from './format';

describe('formatBytes', () => {
  it('moves to the next unit when rounding reaches 1000 (no "1000 kB")', () => {
    expect(formatBytes(999_999, 'en')).toBe('1 MB');
    expect(formatBytes(999_600_000, 'es')).toBe('1 GB');
    expect(formatBytes(999_999_999_999, 'en')).toBe('1 TB');
  });
  it('keeps the usual cases', () => {
    expect(formatBytes(0, 'es')).toBe('0 B');
    expect(formatBytes(1_380_000_000, 'es')).toBe('1,38 GB');
    expect(formatBytes(2.5e15, 'en')).toBe('2,500 TB');
  });
  it('splitBytes agrees with formatBytes at the unit boundary', () => {
    const s = splitBytes(999_999, 'en');
    expect(s.unit).toBe('MB');
    expect(s.value).toBeCloseTo(1, 2);
  });
});

describe('formatThroughput', () => {
  it('uses decimal units and moves up when rounding reaches 1000 (no "1000 KB/s")', () => {
    expect(formatThroughput(999_600, 'en')).toBe('1 MB/s');
    expect(formatThroughput(999_999, 'en')).toBe('1 MB/s');
  });
  it('shows B/s, KB/s, MB/s and GB/s in Spanish', () => {
    expect(formatThroughput(999, 'es')).toBe('999 B/s');
    expect(formatThroughput(1_000, 'es')).toBe('1 KB/s');
    expect(formatThroughput(999_000, 'es')).toBe('999 KB/s');
    expect(formatThroughput(1_000_000, 'es')).toBe('1 MB/s');
    expect(formatThroughput(8_500_000, 'es')).toBe('8,5 MB/s');
    expect(formatThroughput(48_000_000, 'es')).toBe('48 MB/s');
    expect(formatThroughput(1_000_000_000, 'es')).toBe('1 GB/s');
    expect(formatThroughput(1_200_000_000, 'es')).toBe('1,2 GB/s');
  });
  it('shows B/s, KB/s, MB/s and GB/s in English', () => {
    expect(formatThroughput(999, 'en')).toBe('999 B/s');
    expect(formatThroughput(1_000, 'en')).toBe('1 KB/s');
    expect(formatThroughput(999_000, 'en')).toBe('999 KB/s');
    expect(formatThroughput(1_000_000, 'en')).toBe('1 MB/s');
    expect(formatThroughput(8_500_000, 'en')).toBe('8.5 MB/s');
    expect(formatThroughput(1_000_000_000, 'en')).toBe('1 GB/s');
    expect(formatThroughput(1_200_000_000, 'en')).toBe('1.2 GB/s');
  });
});

describe('formatRelative', () => {
  const NOW = Date.parse('2026-11-26T12:00:00Z');
  const iso = (ms: number) => new Date(NOW + ms).toISOString();
  it('rounds into the next unit instead of "60 min" / "24 h"', () => {
    expect(formatRelative(iso(59.6 * 60_000), NOW, 'en')).toBe('in 1h');
    expect(formatRelative(iso(-23.7 * 3_600_000), NOW, 'en')).toBe('yesterday');
  });
  it('keeps sub-minute deltas as "this minute"', () => {
    expect(formatRelative(iso(20_000), NOW, 'en')).toBe('this minute');
  });
});

describe('shared Intl formatters', () => {
  it('reuses one formatter per locale and options', () => {
    expect(numberFormat('es', { style: 'percent' })).toBe(numberFormat('es', { style: 'percent' }));
    expect(numberFormat('es', { style: 'percent' })).not.toBe(numberFormat('en', { style: 'percent' }));
    expect(numberFormat('es', { maximumFractionDigits: 1 })).not.toBe(numberFormat('es', { maximumFractionDigits: 2 }));
    expect(dateTimeFormat('es', { hour: '2-digit' })).toBe(dateTimeFormat('es', { hour: '2-digit' }));
  });
  it('a reused formatter keeps each call independent', () => {
    expect(formatBytes(1_380_000_000, 'es')).toBe('1,38 GB');
    expect(formatBytes(1_386_000_000, 'en')).toBe('1.39 GB');
    expect(formatBytes(1_380_000_000, 'es')).toBe('1,38 GB');
    expect(formatDuration(151_000, 'es')).toBe(formatDuration(151_000, 'es'));
  });
});
