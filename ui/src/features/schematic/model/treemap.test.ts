import { describe, expect, it } from 'vitest';
import { squarify } from './treemap';

describe('squarify', () => {
  it('tiles the whole area with proportional rectangles', () => {
    const items = [{ v: 6 }, { v: 6 }, { v: 4 }, { v: 3 }, { v: 2 }, { v: 2 }, { v: 1 }];
    const rects = squarify(items, (i) => i.v, 600, 400);
    expect(rects).toHaveLength(items.length);
    const area = rects.reduce((s, r) => s + r.w * r.h, 0);
    expect(area).toBeCloseTo(600 * 400, 3);
    for (const r of rects) expect((r.w * r.h) / (600 * 400)).toBeCloseTo(r.item.v / 24, 5);
  });
});
