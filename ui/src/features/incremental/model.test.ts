import { describe, expect, it } from 'vitest';
import {
  estimateModes,
  formatFactor,
  isIncremental,
  optionsForKind,
  RECOMMEND_BYTES,
  RECOMMEND_FILES,
  recommendIncremental,
  reusedShare,
  savingsFactor,
  showsGarbage,
  supportsIncremental,
  versionBytesFor,
} from './model';

const ZIP6 = { compressionLevel: 6, method: 'deflate' as const };
const BASE = { ...ZIP6, timeoutMinutes: 60, retries: 2 };

describe('recommendation', () => {
  it('is for large files sources only, over 5 GB or 10 000 files', () => {
    expect(recommendIncremental('files', { bytes: RECOMMEND_BYTES + 1 })).toBe(true);
    expect(recommendIncremental('files', { files: RECOMMEND_FILES + 1 })).toBe(true);
    expect(recommendIncremental('files', { bytes: RECOMMEND_BYTES, files: RECOMMEND_FILES })).toBe(false);
    expect(recommendIncremental('files', {})).toBe(false);
    // A database always goes in a zip: never recommended, whatever its size.
    expect(recommendIncremental('database', { bytes: 1e12, files: 1e6 })).toBe(false);
    expect(supportsIncremental('database')).toBe(false);
  });
});

describe('estimate', () => {
  it('stores the source once and then what changes', () => {
    const { zipBytes, incrementalBytes } = estimateModes(10e9, ZIP6, 30);
    expect(incrementalBytes).toBeLessThan(zipBytes / 10);
    // 30 zips are 30 times one zip.
    expect(estimateModes(10e9, ZIP6, 1).zipBytes * 30).toBeCloseTo(zipBytes, -2);
  });

  it('gives the retention preview what a version adds', () => {
    expect(versionBytesFor('dedup', 10e9, ZIP6)).toBeLessThan(versionBytesFor('zip', 10e9, ZIP6) / 50);
  });
});

describe('badges and space', () => {
  it('trusts the format the backend sends, not the file name', () => {
    expect(isIncremental({ format: 'dedup' })).toBe(true);
    expect(isIncremental({ format: 'zip' })).toBe(false);
    expect(isIncremental({})).toBe(false);
  });

  it('measures what was reused', () => {
    expect(reusedShare({ logicalBytes: 1000, reusedBytes: 980 })).toBeCloseTo(0.98);
    expect(reusedShare({ logicalBytes: 0, reusedBytes: 0 })).toBe(0);
    expect(reusedShare({ logicalBytes: 10, reusedBytes: 20 })).toBe(1);
  });

  it('says how many times the logical space fits in the physical one', () => {
    expect(savingsFactor(310e9, 4.1e12)).toBeCloseTo(13.2, 1);
    expect(savingsFactor(0, 100)).toBeUndefined();
    expect(savingsFactor(100, 0)).toBeUndefined();
    expect(formatFactor(13.2, 'es')).toBe('×13');
    expect(formatFactor(2.44, 'es')).toBe('×2,4');
    expect(formatFactor(1, 'en')).toBe('×1');
  });

  it('only shows garbage worth compacting', () => {
    expect(showsGarbage(0)).toBe(false);
    expect(showsGarbage(999_999)).toBe(false);
    expect(showsGarbage(3.2e9)).toBe(true);
  });
});

describe('options to save', () => {
  it('never sends the incremental mode for a database, and the full read only with it', () => {
    expect(optionsForKind({ ...BASE, format: 'dedup', fullReadEveryDays: 30 }, 'database')).toEqual({ ...BASE, format: 'zip' });
    expect(optionsForKind({ ...BASE, format: 'zip', fullReadEveryDays: 30 }, 'files')).toEqual({ ...BASE, format: 'zip' });
    expect(optionsForKind({ ...BASE, format: 'dedup', fullReadEveryDays: 7 }, 'files')).toEqual({ ...BASE, format: 'dedup', fullReadEveryDays: 7 });
    // An edit that never touched the mode sends none (the task keeps its own).
    expect(optionsForKind(BASE, 'files')).toEqual(BASE);
  });
});
