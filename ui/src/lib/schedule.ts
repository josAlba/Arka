/**
 * Schedules (SDD §6.3): a small 5-field cron engine (local time, Vixie
 * semantics), the "next N fires" calculator used by `PreviewSchedule`, the
 * visual ↔ cron mapping of the wizard and a readable summary.
 * Pure functions: time and translations are passed in.
 */
import type { TFunction } from 'i18next';
import type { ScheduleDto } from './contracts';

const MINUTE_MS = 60_000;

// ---------------------------------------------------------------------------
// Cron parsing
// ---------------------------------------------------------------------------

export interface CronSpec {
  minutes: ReadonlySet<number>;
  hours: ReadonlySet<number>;
  days: ReadonlySet<number>;
  months: ReadonlySet<number>; // 1..12
  weekdays: ReadonlySet<number>; // 0..6, 0 = Sunday
  /** Day-of-month and day-of-week restricted: Vixie cron ORs them. */
  domRestricted: boolean;
  dowRestricted: boolean;
}

export type CronError = 'fields' | 'syntax' | 'range';

function parseField(raw: string, min: number, max: number): Set<number> | CronError {
  const out = new Set<number>();
  for (const part of raw.split(',')) {
    const m = /^(\*|\d+(?:-\d+)?)(?:\/(\d+))?$/.exec(part);
    if (!m) return 'syntax';
    const [, range = '', stepRaw] = m;
    const step = stepRaw ? Number(stepRaw) : 1;
    if (step < 1) return 'range';
    let lo = min;
    let hi = max;
    if (range !== '*') {
      const [a, b] = range.split('-').map(Number);
      lo = a ?? min;
      hi = b ?? (stepRaw ? max : lo);
    }
    if (lo < min || hi > max || lo > hi) return 'range';
    for (let v = lo; v <= hi; v += step) out.add(v);
  }
  return out;
}

/** `@nicknames` croner (the backend) expands. */
const NICKNAMES: Record<string, string> = {
  '@yearly': '0 0 1 1 *',
  '@annually': '0 0 1 1 *',
  '@monthly': '0 0 1 * *',
  '@weekly': '0 0 * * 0',
  '@daily': '0 0 * * *',
  '@hourly': '0 * * * *',
};
const MONTH_NAMES = ['JAN', 'FEB', 'MAR', 'APR', 'MAY', 'JUN', 'JUL', 'AUG', 'SEP', 'OCT', 'NOV', 'DEC'];
const DAY_NAMES = ['SUN', 'MON', 'TUE', 'WED', 'THU', 'FRI', 'SAT'];

/** `JAN`…`DEC` / `SUN`…`SAT` (any case) → numbers, as croner does. */
function replaceNames(field: string, names: readonly string[], first: number): string {
  return field.toUpperCase().replace(/[A-Z]{3}/g, (name) => {
    const i = names.indexOf(name);
    return i < 0 ? name : String(i + first);
  });
}

export function parseCron(expression: string): CronSpec | CronError {
  const trimmed = expression.trim();
  const fields = (NICKNAMES[trimmed.toLowerCase()] ?? trimmed).split(/\s+/);
  if (fields.length !== 5) return 'fields';
  const [mi = '', ho = '', domRaw = '', moRaw = '', dowRaw = ''] = fields;
  // croner: `?` means `*` in day-of-month and day-of-week.
  const dom = domRaw.replaceAll('?', '*');
  const mo = replaceNames(moRaw, MONTH_NAMES, 1);
  const dow = replaceNames(dowRaw, DAY_NAMES, 0).replaceAll('?', '*');
  const minutes = parseField(mi, 0, 59);
  const hours = parseField(ho, 0, 23);
  const days = parseField(dom, 1, 31);
  const months = parseField(mo, 1, 12);
  const weekdaysRaw = parseField(dow, 0, 7);
  for (const f of [minutes, hours, days, months, weekdaysRaw]) if (typeof f === 'string') return f;
  const weekdays = new Set<number>();
  for (const d of weekdaysRaw as Set<number>) weekdays.add(d % 7);
  return {
    minutes: minutes as Set<number>,
    hours: hours as Set<number>,
    days: days as Set<number>,
    months: months as Set<number>,
    weekdays,
    domRestricted: dom !== '*',
    dowRestricted: dow !== '*',
  };
}

function dayMatches(spec: CronSpec, d: Date): boolean {
  const dom = spec.days.has(d.getDate());
  const dow = spec.weekdays.has(d.getDay());
  if (spec.domRestricted && spec.dowRestricted) return dom || dow;
  if (spec.domRestricted) return dom;
  if (spec.dowRestricted) return dow;
  return true;
}

/** The single hour and minute of a "fixed-time" job (croner), or null. */
function fixedTime(spec: CronSpec): { hour: number; minute: number } | null {
  if (spec.hours.size !== 1 || spec.minutes.size !== 1) return null;
  const [hour = 0] = spec.hours;
  const [minute = 0] = spec.minutes;
  return { hour, minute };
}

/** First instant after a DST gap that contains `shifted` (a wall time the gap moved forward). */
function gapEnd(shifted: Date): number {
  const offset = shifted.getTimezoneOffset();
  let t = shifted.getTime();
  while (new Date(t - MINUTE_MS).getTimezoneOffset() === offset) t -= MINUTE_MS;
  return t;
}

/** First fire strictly after `after` (ms), or null within ~4 years. */
export function nextCronFire(spec: CronSpec, after: number): number | null {
  const d = new Date(after);
  d.setSeconds(0, 0);
  d.setMinutes(d.getMinutes() + 1);
  const limit = after + 4 * 366 * 24 * 60 * MINUTE_MS;
  const fixed = fixedTime(spec);
  while (d.getTime() <= limit) {
    if (!spec.months.has(d.getMonth() + 1)) {
      d.setMonth(d.getMonth() + 1, 1);
      d.setHours(0, 0, 0, 0);
      continue;
    }
    if (!dayMatches(spec, d)) {
      d.setDate(d.getDate() + 1);
      d.setHours(0, 0, 0, 0);
      continue;
    }
    if (fixed) {
      // croner: a fixed-time job whose wall time falls in a DST gap fires at the
      // first valid time after the gap that day (instead of skipping the day).
      const wall = new Date(d.getFullYear(), d.getMonth(), d.getDate(), fixed.hour, fixed.minute);
      if (wall.getHours() !== fixed.hour || wall.getMinutes() !== fixed.minute) {
        const end = gapEnd(wall);
        if (end > after) return end;
        d.setDate(d.getDate() + 1);
        d.setHours(0, 0, 0, 0);
        continue;
      }
    }
    if (!spec.hours.has(d.getHours())) {
      d.setHours(d.getHours() + 1, 0, 0, 0);
      continue;
    }
    if (!spec.minutes.has(d.getMinutes())) {
      d.setMinutes(d.getMinutes() + 1, 0, 0);
      continue;
    }
    return d.getTime();
  }
  return null;
}

/** Next `count` fires of a schedule after `now`. Interval schedules are anchored at `anchor`. */
export function nextFires(schedule: ScheduleDto, now: number, count: number, anchor = now): number[] {
  const out: number[] = [];
  if (schedule.kind === 'manual' || schedule.kind === 'whenConnected') return out;
  if (schedule.kind === 'interval') {
    const step = Math.max(1, schedule.everyMinutes) * MINUTE_MS;
    let t = anchor;
    if (t <= now) t += Math.ceil((now - t + 1) / step) * step;
    for (let i = 0; i < count; i++) out.push(t + i * step);
    return out;
  }
  const spec = parseCron(schedule.expression);
  if (typeof spec === 'string') return out;
  let t = now;
  for (let i = 0; i < count; i++) {
    const next = nextCronFire(spec, t);
    if (next === null) break;
    out.push(next);
    t = next;
  }
  return out;
}

/** Every fire in [from, to). Bounded by `max` (simulations). */
export function firesBetween(schedule: ScheduleDto, from: number, to: number, max = 20_000, anchor = from): number[] {
  const out: number[] = [];
  if (schedule.kind === 'manual' || schedule.kind === 'whenConnected') return out;
  if (schedule.kind === 'interval') {
    const step = Math.max(1, schedule.everyMinutes) * MINUTE_MS;
    let t = anchor;
    if (t < from) t += Math.ceil((from - t) / step) * step;
    else t -= Math.floor((t - from) / step) * step;
    for (; t < to && out.length < max; t += step) out.push(t);
    return out;
  }
  const spec = parseCron(schedule.expression);
  if (typeof spec === 'string') return out;
  let t = from - 1;
  while (out.length < max) {
    const next = nextCronFire(spec, t);
    if (next === null || next >= to) break;
    out.push(next);
    t = next;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Validation (domain invariant mirrored for instant feedback)
// ---------------------------------------------------------------------------

export const MIN_SEPARATION_MIN = 5;

export type ScheduleIssue = CronError | 'tooFrequent' | 'noDays' | 'never';

/** Smallest gap between two consecutive fires over the next week. */
function minGapMinutes(schedule: ScheduleDto, now: number): number {
  const fires = nextFires(schedule, now, 300);
  let gap = Infinity;
  for (let i = 1; i < fires.length; i++) gap = Math.min(gap, ((fires[i] ?? 0) - (fires[i - 1] ?? 0)) / MINUTE_MS);
  return gap;
}

export function validateSchedule(schedule: ScheduleDto, now: number): ScheduleIssue | null {
  if (schedule.kind === 'manual') return null;
  if (schedule.kind === 'whenConnected') return schedule.minIntervalHours < 1 ? 'tooFrequent' : null;
  if (schedule.kind === 'interval') {
    return schedule.everyMinutes < MIN_SEPARATION_MIN ? 'tooFrequent' : null;
  }
  const spec = parseCron(schedule.expression);
  if (typeof spec === 'string') return spec;
  if (nextFires(schedule, now, 1).length === 0) return 'never';
  return minGapMinutes(schedule, now) < MIN_SEPARATION_MIN ? 'tooFrequent' : null;
}

// ---------------------------------------------------------------------------
// Visual picker ↔ ScheduleDto
// ---------------------------------------------------------------------------

/** ISO weekday: 1 = Monday … 7 = Sunday (the order the picker shows). */
export type IsoDay = 1 | 2 | 3 | 4 | 5 | 6 | 7;
export const ISO_DAYS: readonly IsoDay[] = [1, 2, 3, 4, 5, 6, 7];

export type ScheduleDraft =
  | { mode: 'weekly'; days: IsoDay[]; hour: number; minute: number }
  | { mode: 'interval'; hours: number }
  | { mode: 'cron'; expression: string }
  | { mode: 'manual' }
  /** «Al conectarlo» (SDD §6.3.1): only for a source on a removable volume. */
  | { mode: 'whenConnected'; minIntervalHours: number };

const pad = (n: number) => String(n).padStart(2, '0');

export function draftToSchedule(draft: ScheduleDraft): ScheduleDto {
  switch (draft.mode) {
    case 'manual':
      return { kind: 'manual' };
    case 'whenConnected':
      return { kind: 'whenConnected', minIntervalHours: Math.max(1, Math.round(draft.minIntervalHours)) };
    case 'interval':
      return { kind: 'interval', everyMinutes: Math.round(draft.hours * 60) };
    case 'cron':
      return { kind: 'cron', expression: draft.expression.trim() };
    case 'weekly': {
      const days = [...new Set(draft.days)].sort((a, b) => a - b);
      const dow = days.length === 7 || days.length === 0 ? '*' : days.map((d) => d % 7).sort((a, b) => a - b).join(',');
      return { kind: 'cron', expression: `${draft.minute} ${draft.hour} * * ${dow}` };
    }
  }
}

/** Reads a stored schedule back into the picker (simple crons become "weekly"). */
export function scheduleToDraft(schedule: ScheduleDto): ScheduleDraft {
  if (schedule.kind === 'manual') return { mode: 'manual' };
  if (schedule.kind === 'whenConnected') return { mode: 'whenConnected', minIntervalHours: schedule.minIntervalHours };
  if (schedule.kind === 'interval') return { mode: 'interval', hours: schedule.everyMinutes / 60 };
  const m = /^(\d{1,2}) (\d{1,2}) \* \* (\*|[0-7](?:,[0-7])*)$/.exec(schedule.expression.trim());
  if (m) {
    const minute = Number(m[1]);
    const hour = Number(m[2]);
    if (minute <= 59 && hour <= 23) {
      const days: IsoDay[] =
        m[3] === '*'
          ? [...ISO_DAYS]
          : [...new Set((m[3] ?? '').split(',').map((d) => (Number(d) % 7 === 0 ? 7 : Number(d)) as IsoDay))].sort((a, b) => a - b);
      return { mode: 'weekly', days, hour, minute };
    }
  }
  return { mode: 'cron', expression: schedule.expression };
}

/** Typical period between fires, for "stale" checks and size estimates. */
export function typicalIntervalMs(schedule: ScheduleDto, now: number): number | null {
  if (schedule.kind === 'manual' || schedule.kind === 'whenConnected') return null;
  if (schedule.kind === 'interval') return schedule.everyMinutes * MINUTE_MS;
  const fires = nextFires(schedule, now, 15);
  if (fires.length < 2) return null;
  return ((fires.at(-1) ?? 0) - (fires[0] ?? 0)) / (fires.length - 1);
}

// ---------------------------------------------------------------------------
// Readable summary
// ---------------------------------------------------------------------------

/** "Cada día a las 03:15", "Lunes, miércoles y viernes a las 02:00", "Cada 6 horas"… */
export function describeSchedule(schedule: ScheduleDto, t: TFunction, locale: string): string {
  const draft = scheduleToDraft(schedule);
  switch (draft.mode) {
    case 'manual':
      return t('schedule.summary.manual');
    case 'whenConnected':
      return t('schedule.summary.whenConnected', { count: draft.minIntervalHours });
    case 'interval': {
      const minutes = Math.round(draft.hours * 60);
      if (minutes % 60 !== 0) return t('schedule.summary.everyMinutes', { count: minutes });
      return t('schedule.summary.everyHours', { count: minutes / 60 });
    }
    case 'cron': {
      const hourly = /^(\d{1,2}) (\*|\*\/(\d{1,2})) \* \* \*$/.exec(draft.expression.trim());
      const every = hourly?.[3] ? Number(hourly[3]) : 1;
      // `*/N` restarts at midnight: it is "every N hours" only when N divides 24.
      if (hourly && Number(hourly[1]) <= 59 && every > 0 && 24 % every === 0) {
        return t('schedule.summary.hourlyAt', { count: every, minute: pad(Number(hourly[1])) });
      }
      return t('schedule.summary.cron', { expression: draft.expression });
    }
    case 'weekly': {
      const time = `${pad(draft.hour)}:${pad(draft.minute)}`;
      const d = draft.days;
      if (d.length === 7) return t('schedule.summary.daily', { time });
      if (d.length === 5 && d.every((x) => x <= 5)) return t('schedule.summary.weekdays', { time });
      if (d.length === 2 && d[0] === 6 && d[1] === 7) return t('schedule.summary.weekends', { time });
      const names = d.map((x) => weekdayName(x, locale, 'long'));
      const list = new Intl.ListFormat(locale, { style: 'long', type: 'conjunction' }).format(names);
      if (d.length === 1) return t('schedule.summary.weekly', { day: list, time });
      return t('schedule.summary.days', { days: capitalize(list), time });
    }
  }
}

/** Monday 2024-01-01 is a fixed reference to name ISO weekdays. */
export function weekdayName(day: IsoDay, locale: string, width: 'long' | 'short' | 'narrow'): string {
  const ref = new Date(2024, 0, day);
  return new Intl.DateTimeFormat(locale, { weekday: width }).format(ref);
}

function capitalize(s: string): string {
  return s.charAt(0).toLocaleUpperCase() + s.slice(1);
}
