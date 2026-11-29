/**
 * The pure layout of the calendar of copies (SDD §14.16): the week or day range, the rows (by
 * server or by group, with the manual and "Al conectarlo" lanes apart), the horizontal
 * position of blocks, overlaps and bands, the sub-lanes of overlapping blocks in a row, and
 * the time a dragged block lands on (snapped to 5 minutes). The domain facts (occurrences,
 * average durations, overlaps) come from `GetCalendar`; this only places them.
 */
import type { CalendarBandDto, CalendarBlockDto, CalendarDto, CalendarOverlapDto, CalendarPlanDto } from '@/lib/contracts-daily';
import type { IdentityDto } from '@/lib/contracts';

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;
export const SNAP = 5 * MINUTE;

export type CalendarView = 'week' | 'day';
export type RowsBy = 'server' | 'group';

/** Local midnight of the day of `t`. */
export function startOfDay(t: number): number {
  const d = new Date(t);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Monday 00:00 of the ISO week of `t` (local time). */
export function startOfWeek(t: number): number {
  const d = new Date(startOfDay(t));
  const iso = (d.getDay() + 6) % 7;
  d.setDate(d.getDate() - iso);
  return d.getTime();
}

/** The range shown: the ISO week or the day of `anchor` (local days; DST-safe). */
export function rangeOf(view: CalendarView, anchor: number): { from: number; to: number; days: number[] } {
  const from = view === 'week' ? startOfWeek(anchor) : startOfDay(anchor);
  const count = view === 'week' ? 7 : 1;
  const days: number[] = [];
  const d = new Date(from);
  for (let i = 0; i < count; i++) {
    days.push(d.getTime());
    d.setDate(d.getDate() + 1);
  }
  return { from, to: d.getTime(), days };
}

/** The anchor of the previous (-1) or next (+1) range. */
export function shift(view: CalendarView, anchor: number, by: -1 | 1): number {
  const d = new Date(anchor);
  d.setDate(d.getDate() + by * (view === 'week' ? 7 : 1));
  return d.getTime();
}

/** Pixels per hour of each view (the week scrolls horizontally). */
export const PX_PER_HOUR: Record<CalendarView, number> = { week: 22, day: 52 };

/**
 * The narrowest a copy block is drawn (px): its outcome icon (11 px) whole and centred inside its
 * border. A short copy keeps its exact start and grows to the right.
 */
export const MIN_BLOCK_PX = 20;

/** From this width (px) a block also shows the name of its task; narrower, only its tooltip and label do. */
export const NAME_MIN_PX = 56;

/**
 * Left offset and width (px) of `[start, end)` inside `[from, to)`, clipped. `null`: outside.
 * `minWidth`: the narrowest it is drawn (the start stays, the width grows to the right).
 */
export function span(start: number, end: number, from: number, to: number, pxPerHour: number, minWidth = 4): { left: number; width: number } | null {
  const s = Math.max(start, from);
  const e = Math.min(end, to);
  if (e <= s) return null;
  const px = pxPerHour / HOUR;
  return { left: (s - from) * px, width: Math.max(minWidth, (e - s) * px) };
}

export interface Row {
  key: string;
  label: string;
  identity?: IdentityDto;
  plans: CalendarPlanDto[];
  /** Lane of manual / on-connect tasks (no time). */
  lane?: 'manual' | 'onConnect';
}

/** One row per server or group (in name order; "Sin grupo" last), then the untimed lanes. */
export function rowsOf(plans: CalendarPlanDto[], by: RowsBy, ungrouped: string): Row[] {
  const timed = plans.filter((p) => p.lane === 'scheduled');
  const rows = new Map<string, Row>();
  for (const p of timed) {
    const key = by === 'server' ? p.serverId : (p.groupId ?? '');
    const label = by === 'server' ? p.serverName : (p.groupName ?? ungrouped);
    const row = rows.get(key) ?? { key, label, ...(by === 'server' ? { identity: p.identity } : {}), plans: [] };
    row.plans.push(p);
    rows.set(key, row);
  }
  const sorted = [...rows.values()].sort((a, b) => (a.key === '' ? 1 : b.key === '' ? -1 : a.label.localeCompare(b.label)));
  for (const lane of ['onConnect', 'manual'] as const) {
    const members = plans.filter((p) => p.lane === lane);
    if (members.length > 0) sorted.push({ key: `lane:${lane}`, label: lane, plans: members, lane });
  }
  return sorted;
}

/** Greedy interval partitioning: the sub-lane of each block of a row and how many lanes. */
export function subLanes(blocks: { id: string; start: number; end: number }[]): { lane: Map<string, number>; count: number } {
  const sorted = [...blocks].sort((a, b) => a.start - b.start || a.end - b.end || a.id.localeCompare(b.id));
  const ends: number[] = [];
  const lane = new Map<string, number>();
  for (const b of sorted) {
    let i = ends.findIndex((end) => end <= b.start);
    if (i === -1) {
      i = ends.length;
      ends.push(b.end);
    } else {
      ends[i] = b.end;
    }
    lane.set(b.id, i);
  }
  return { lane, count: Math.max(1, ends.length) };
}

export interface PlacedBlock {
  id: string;
  block: CalendarBlockDto;
  plan: CalendarPlanDto;
  start: number;
  end: number;
  left: number;
  width: number;
  lane: number;
  past: boolean;
}

/** The blocks of a row, placed. */
export function placeRow(row: Row, calendar: CalendarDto, view: CalendarView): { blocks: PlacedBlock[]; lanes: number } {
  const from = Date.parse(calendar.from);
  const to = Date.parse(calendar.to);
  const now = Date.parse(calendar.now);
  const px = PX_PER_HOUR[view];
  const ids = new Set(row.plans.map((p) => p.planId));
  // The time a block of minimum width takes on the axis: blocks that touch because of it are
  // stacked like real overlaps, never drawn over each other.
  const minMs = (MIN_BLOCK_PX / px) * HOUR;
  const raw = calendar.blocks
    .filter((b) => ids.has(b.planId))
    .flatMap((b, i) => {
      const plan = row.plans.find((p) => p.planId === b.planId);
      const start = Date.parse(b.start);
      const end = Date.parse(b.end);
      const box = span(start, end, from, to, px, MIN_BLOCK_PX);
      if (!plan || !box) return [];
      const shown = Math.max(start, from);
      return [{ id: `${b.planId}:${b.start}:${i}`, block: b, plan, start, end, box, drawn: { start: shown, end: Math.max(Math.min(end, to), shown + minMs) } }];
    });
  const { lane, count } = subLanes(raw.map((r) => ({ id: r.id, ...r.drawn })));
  const blocks: PlacedBlock[] = raw.map((r) => ({
    id: r.id,
    block: r.block,
    plan: r.plan,
    start: r.start,
    end: r.end,
    ...r.box,
    lane: lane.get(r.id) ?? 0,
    past: r.block.kind !== 'scheduled' && r.block.kind !== 'running' && r.end <= now,
  }));
  return { blocks, lanes: count };
}

/** Overlap and band stretches as boxes along the axis. */
export function stretches<T extends CalendarOverlapDto | CalendarBandDto>(items: T[], calendar: CalendarDto, view: CalendarView): (T & { left: number; width: number })[] {
  const from = Date.parse(calendar.from);
  const to = Date.parse(calendar.to);
  return items.flatMap((item) => {
    const box = span(Date.parse(item.start), Date.parse(item.end), from, to, PX_PER_HOUR[view]);
    return box ? [{ ...item, ...box }] : [];
  });
}

/** Where a block dragged by `dx` pixels starts: snapped to 5 minutes. */
export function dropTime(start: number, dx: number, view: CalendarView): number {
  const ms = (dx / PX_PER_HOUR[view]) * HOUR;
  return Math.round((start + ms) / SNAP) * SNAP;
}

/** Overlaps that touch a row: per server ones of its servers, global and destination ones of its plans. */
export function rowOverlaps(row: Row, overlaps: CalendarOverlapDto[]): CalendarOverlapDto[] {
  const servers = new Set(row.plans.map((p) => p.serverId));
  const plans = new Set(row.plans.map((p) => p.planId));
  return overlaps.filter((o) => (o.kind === 'server' ? o.serverId !== undefined && servers.has(o.serverId) : o.planIds.some((id) => plans.has(id))));
}
