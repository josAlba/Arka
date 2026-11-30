import { describe, expect, it } from 'vitest';
import { groupByDay, headerIndexFor, isIncremental, savings, shortHash } from './rows';

const iso = (d: number, h: number) => new Date(2026, 10, d, h).toISOString();

describe('day groups', () => {
  const items = [
    { id: 'a', ts: iso(26, 9), bytes: 10 },
    { id: 'b', ts: iso(26, 3), bytes: 5 },
    { id: 'c', ts: iso(25, 23), bytes: 1 },
  ];
  const rows = groupByDay(items, (x) => x.ts, (x) => x.id, (x) => x.bytes);

  it('puts a header before each local day with its count and bytes', () => {
    expect(rows.map((r) => r.kind)).toEqual(['day', 'item', 'item', 'day', 'item']);
    expect(rows[0]).toMatchObject({ kind: 'day', count: 2, bytes: 15 });
    expect(rows[3]).toMatchObject({ kind: 'day', count: 1, bytes: 1 });
  });

  it('finds the header of any row (sticky header)', () => {
    expect(headerIndexFor(rows, 2)).toBe(0);
    expect(headerIndexFor(rows, 4)).toBe(3);
    expect(headerIndexFor(rows, 3)).toBe(3);
  });
});

describe('version figures', () => {
  it('computes compression savings', () => {
    expect(savings(1000, 150)).toBeCloseTo(0.85);
    expect(savings(0, 10)).toBe(0);
    expect(savings(100, 120)).toBe(0);
  });

  it('abbreviates hashes', () => {
    expect(shortHash('9f2c0000000000000000e41a')).toBe('9f2c…e41a');
    expect(shortHash('abc')).toBe('abc');
  });
});

describe('incremental versions', () => {
  it('are the ones the backend says are deduplicated (not by their file name)', () => {
    expect(isIncremental({ format: 'dedup' })).toBe(true);
    expect(isIncremental({ format: 'zip' })).toBe(false);
    expect(isIncremental({})).toBe(false);
  });
});
