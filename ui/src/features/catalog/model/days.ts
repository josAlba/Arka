/** Local-day helpers shared by the heatmap, the day groups and the date filter. */

export const DAY_MS = 86_400_000;

/** Midnight (local) of the day containing `ms`. */
export function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Midnight of the day `n` days after the one containing `ms` (DST-safe). */
export function addDays(ms: number, n: number): number {
  const d = new Date(startOfDay(ms));
  d.setDate(d.getDate() + n);
  return d.getTime();
}

/** "2026-10-26" in local time: the bucket key of a day. */
export function dayKey(ms: number): string {
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** [from, to) of the local day containing `ms`, as ISO instants. */
export function dayRange(ms: number): { from: string; to: string } {
  return { from: new Date(startOfDay(ms)).toISOString(), to: new Date(addDays(ms, 1)).toISOString() };
}

/** Monday (local) of the ISO week containing `ms`. */
export function startOfIsoWeek(ms: number): number {
  const d = new Date(startOfDay(ms));
  const dow = (d.getDay() + 6) % 7; // Monday = 0
  d.setDate(d.getDate() - dow);
  return d.getTime();
}
