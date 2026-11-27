/** Squarified treemap (Bruls et al.) — pure layout for the panel's breakdown. */
export interface TreemapRect<T> {
  item: T;
  x: number;
  y: number;
  w: number;
  h: number;
}

export function squarify<T>(items: readonly T[], value: (item: T) => number, width: number, height: number): TreemapRect<T>[] {
  const total = items.reduce((s, i) => s + Math.max(0, value(i)), 0);
  if (total <= 0 || width <= 0 || height <= 0) return [];
  const scale = (width * height) / total;
  const queue = [...items]
    .filter((i) => value(i) > 0)
    .sort((a, b) => value(b) - value(a))
    .map((item) => ({ item, area: value(item) * scale }));

  const out: TreemapRect<T>[] = [];
  let x = 0;
  let y = 0;
  let w = width;
  let h = height;

  const worst = (row: { area: number }[], side: number) => {
    const sum = row.reduce((s, r) => s + r.area, 0);
    let max = 0;
    let min = Infinity;
    for (const r of row) {
      max = Math.max(max, r.area);
      min = Math.min(min, r.area);
    }
    const s2 = side * side;
    const sum2 = sum * sum;
    return Math.max((s2 * max) / sum2, sum2 / (s2 * min));
  };

  while (queue.length > 0) {
    const side = Math.min(w, h);
    const row: { item: T; area: number }[] = [];
    while (queue.length > 0) {
      const next = queue[0];
      if (!next) break;
      if (row.length === 0 || worst([...row, next], side) <= worst(row, side)) {
        row.push(next);
        queue.shift();
      } else break;
    }
    const sum = row.reduce((s, r) => s + r.area, 0);
    if (w >= h) {
      const rw = sum / h;
      let cy = y;
      for (const r of row) {
        const rh = r.area / rw;
        out.push({ item: r.item, x, y: cy, w: rw, h: rh });
        cy += rh;
      }
      x += rw;
      w -= rw;
    } else {
      const rh = sum / w;
      let cx = x;
      for (const r of row) {
        const rw = r.area / rh;
        out.push({ item: r.item, x: cx, y, w: rw, h: rh });
        cx += rw;
      }
      y += rh;
      h -= rh;
    }
  }
  return out;
}
