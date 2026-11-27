/**
 * Lane layout of the commit graph (SDD §14.10, "estilo GitKraken"). Pure: commits in, one
 * row per commit out, with the column of its node and the segments to draw above and below
 * it. The commits come children before parents (`--date-order`), as the backend pages them.
 *
 * A lane is a column that waits for a commit (the next parent of a branch). A commit takes
 * the leftmost lane that waits for it; the other lanes that waited for it converge into its
 * node (the fork, seen from above). Its first parent keeps its lane and colour; every
 * other parent (a merge) continues in the lane already waiting for it or in a new one, with a
 * new colour. Lanes that free up at the right are dropped, so the graph stays narrow.
 */

export interface LaneCommit {
  id: string;
  parents: readonly string[];
}

/** A segment inside a row: from column `from` to column `to`. */
export interface LaneSegment {
  from: number;
  to: number;
  /** Index of the colour of the lane (`% palette length`). */
  color: number;
}

export interface LaneRow {
  id: string;
  /** Column of the node. */
  lane: number;
  color: number;
  /** From the top edge to the middle of the row (the node, or straight through). */
  top: LaneSegment[];
  /** From the middle to the bottom edge (to the parents, or straight through). */
  bottom: LaneSegment[];
  /** A merge commit (two or more parents). */
  merge: boolean;
}

export interface LaneLayout {
  rows: LaneRow[];
  /** Widest row (columns). */
  width: number;
}

export function layoutLanes(commits: readonly LaneCommit[]): LaneLayout {
  // `active[l]`: the commit lane `l` waits for (`null`: free).
  let active: (string | null)[] = [];
  let colors: number[] = [];
  let nextColor = 0;
  let width = 0;
  const rows: LaneRow[] = [];

  const freeSlot = (after = -1): number => {
    for (let l = after + 1; l < active.length; l++) if (active[l] === null) return l;
    for (let l = 0; l <= after && l < active.length; l++) if (active[l] === null) return l;
    active.push(null);
    colors.push(0);
    return active.length - 1;
  };

  for (const commit of commits) {
    const waiting: number[] = [];
    active.forEach((id, l) => {
      if (id === commit.id) waiting.push(l);
    });
    let lane: number;
    if (waiting.length > 0) {
      lane = waiting[0] ?? 0;
    } else {
      // A branch tip: nobody waited for it.
      lane = freeSlot();
      colors[lane] = nextColor++;
    }
    const color = colors[lane] ?? 0;

    const top: LaneSegment[] = [];
    active.forEach((id, l) => {
      if (id === null) return;
      if (id === commit.id) top.push({ from: l, to: lane, color: colors[l] ?? 0 });
      else top.push({ from: l, to: l, color: colors[l] ?? 0 });
    });

    // The lanes that converged here are free now.
    for (const l of waiting) active[l] = null;
    const fromNode = new Set<number>();
    const [first, ...others] = commit.parents;
    if (first !== undefined) {
      // The first parent continues the branch in its lane (if another lane already waits
      // for it, both converge at that commit: the fork).
      active[lane] = first;
      colors[lane] = color;
      fromNode.add(lane);
    }
    // Lanes that already waited for another parent keep their straight line too.
    const joined = new Set<number>();
    for (const parent of others) {
      const existing = active.indexOf(parent);
      if (existing >= 0) {
        fromNode.add(existing);
        joined.add(existing);
      } else {
        const slot = freeSlot(lane);
        active[slot] = parent;
        colors[slot] = nextColor++;
        fromNode.add(slot);
      }
    }

    const bottom: LaneSegment[] = [];
    active.forEach((id, l) => {
      if (id === null) return;
      if (fromNode.has(l)) bottom.push({ from: lane, to: l, color: colors[l] ?? 0 });
      if (!fromNode.has(l) || joined.has(l)) bottom.push({ from: l, to: l, color: colors[l] ?? 0 });
    });

    // Drop the free lanes at the right.
    while (active.length > 0 && active[active.length - 1] === null) {
      active = active.slice(0, -1);
      colors = colors.slice(0, -1);
    }
    const used = Math.max(lane, ...top.map((s) => Math.max(s.from, s.to)), ...bottom.map((s) => Math.max(s.from, s.to))) + 1;
    width = Math.max(width, used);
    rows.push({ id: commit.id, lane, color, top, bottom, merge: commit.parents.length > 1 });
  }
  return { rows, width };
}
