import { describe, expect, it } from 'vitest';
import { layoutLanes, type LaneCommit } from './lanes';

const c = (id: string, ...parents: string[]): LaneCommit => ({ id, parents });

describe('layoutLanes', () => {
  it('keeps a linear history in one lane', () => {
    const { rows, width } = layoutLanes([c('c3', 'c2'), c('c2', 'c1'), c('c1')]);
    expect(rows.map((r) => r.lane)).toEqual([0, 0, 0]);
    expect(width).toBe(1);
    expect(rows[2]?.bottom).toEqual([]);
    expect(rows[0]?.top).toEqual([]);
  });

  it('opens a lane for the second parent of a merge and closes it at the fork', () => {
    // m merges f (feature) into b (main); both come from a.
    const { rows, width } = layoutLanes([c('m', 'b', 'f'), c('f', 'a'), c('b', 'a'), c('a')]);
    const [m, f, b, a] = rows;
    expect(m?.merge).toBe(true);
    expect(m?.lane).toBe(0);
    expect(m?.bottom.map((s) => [s.from, s.to])).toEqual([[0, 0], [0, 1]]);
    expect(f?.lane).toBe(1);
    expect(b?.lane).toBe(0);
    // At the fork the feature lane converges into the node of `a`.
    expect(a?.lane).toBe(0);
    expect(a?.top.map((s) => [s.from, s.to])).toEqual([[0, 0], [1, 0]]);
    expect(width).toBe(2);
    expect(m?.color).not.toBe(f?.color);
  });

  it('gives every branch tip its own lane and colour', () => {
    const { rows } = layoutLanes([c('x', 'base'), c('y', 'base'), c('base')]);
    expect(rows[0]?.lane).toBe(0);
    expect(rows[1]?.lane).toBe(1);
    expect(rows[0]?.color).not.toBe(rows[1]?.color);
    expect(rows[2]?.top).toHaveLength(2);
  });

  it('reuses freed lanes and keeps every parent connected', () => {
    // A history with several features merged one after the other.
    const commits = [
      c('m2', 'm1', 'f2'),
      c('f2', 'm1'),
      c('m1', 'd', 'f1'),
      c('f1', 'd'),
      c('d', 'base'),
      c('base'),
    ];
    const { rows, width } = layoutLanes(commits);
    expect(width).toBeLessThanOrEqual(2);
    // Every bottom segment of a row reaches a column some later row takes from the top.
    for (let i = 0; i < rows.length - 1; i++) {
      const below = rows[i + 1];
      const ends = new Set(rows[i]?.bottom.map((s) => s.to));
      const starts = new Set(below?.top.map((s) => s.from));
      expect(ends).toEqual(starts);
    }
  });

  it('leaves parents outside the page as open lanes', () => {
    const { rows } = layoutLanes([c('b', 'a'), c('z', 'y')]);
    expect(rows[1]?.top.map((s) => s.from)).toEqual([0]);
    expect(rows[1]?.lane).toBe(1);
    expect(rows[1]?.bottom.map((s) => s.to).sort()).toEqual([0, 1]);
  });

  it('scales to thousands of commits', () => {
    const many: LaneCommit[] = [];
    for (let i = 3000; i > 0; i--) many.push(c(`c${i}`, ...(i > 1 ? [`c${i - 1}`] : [])));
    const t0 = performance.now();
    const { rows, width } = layoutLanes(many);
    expect(rows).toHaveLength(3000);
    expect(width).toBe(1);
    expect(performance.now() - t0).toBeLessThan(500);
  });
});
