import { describe, expect, it } from 'vitest';
import { defaultOther, rowDelta, shares, tableCounts } from './compare';

const v = (id: string, createdAt: string) => ({ id, createdAt });

describe('compare helpers', () => {
  it('defaults to the version just before, else the newest other one', () => {
    const list = [v('c', '2026-11-03'), v('b', '2026-11-02'), v('a', '2026-11-01')];
    expect(defaultOther(list, v('b', '2026-11-02'))).toBe('a');
    expect(defaultOther(list, v('a', '2026-11-01'))).toBe('c');
    expect(defaultOther([v('c', '2026-11-03')], v('c', '2026-11-03'))).toBeUndefined();
  });
  it('counts tables by change (absent = unchanged)', () => {
    expect(
      tableCounts([
        { name: 'a', change: 'added', contentChanged: true },
        { name: 'b', change: 'modified', contentChanged: true },
        { name: 'c', contentChanged: false },
        { name: 'd', contentChanged: false },
      ]),
    ).toEqual({ added: 1, modified: 1, removed: 0, unchanged: 2 });
  });
  it('shares add up to one', () => {
    expect(shares({ added: 1, modified: 1, removed: 0, unchanged: 2 })).toEqual({ added: 0.25, modified: 0.25, removed: 0, unchanged: 0.5 });
    expect(shares({ added: 0, modified: 0, removed: 0, unchanged: 0 })).toEqual({ added: 0, modified: 0, removed: 0, unchanged: 0 });
  });
  it('row deltas', () => {
    expect(rowDelta(10, 15)).toEqual({ sign: 'up', value: 5 });
    expect(rowDelta(10, 4)).toEqual({ sign: 'down', value: 6 });
    expect(rowDelta(undefined, undefined)).toEqual({ sign: 'same', value: 0 });
  });
});
