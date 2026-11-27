/**
 * The choices of "Pausar copias ▸" (SDD §14.15), the same as the native menu
 * (`app/src/tray/pause.rs`): 1 h, until tomorrow at 08:00 (local time) or until resumed.
 */
import type { SchedulePauseDto } from '@/lib/contracts-tray';

export type PauseChoice = 'hour' | 'tomorrow' | 'forever';

/** "Hasta mañana" ends at this local hour. */
export const TOMORROW_HOUR = 8;

/** When a pause chosen at `now` ends (ISO), or `null` until resumed. */
export function pauseUntil(choice: PauseChoice, now: Date): string | null {
  if (choice === 'forever') return null;
  if (choice === 'hour') return new Date(now.getTime() + 3_600_000).toISOString();
  const end = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, TOMORROW_HOUR, 0, 0, 0);
  return end.toISOString();
}

export type UntilKey = 'at' | 'tomorrow' | 'date' | 'resumed';

function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

/** `hasta las 18:00`, `hasta mañana a las 08:00`, `hasta el 30/11…` or `hasta que las reanudes`. */
export function untilParts(pause: Pick<SchedulePauseDto, 'until'>, now: Date, locale: string): { key: UntilKey; time?: string; date?: string } {
  if (!pause.until) return { key: 'resumed' };
  const until = new Date(pause.until);
  const time = until.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hour12: false });
  if (sameDay(until, now)) return { key: 'at', time };
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  if (sameDay(until, tomorrow)) return { key: 'tomorrow', time };
  return { key: 'date', time, date: until.toLocaleDateString(locale, { day: 'numeric', month: 'numeric' }) };
}

/** "hoy 03:15", "mañana 03:15", "30/11 03:15". */
export function whenParts(iso: string, now: Date, locale: string): { key: 'today' | 'tomorrow' | 'later'; time: string; date: string } {
  const at = new Date(iso);
  const time = at.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit', hour12: false });
  const date = at.toLocaleDateString(locale, { day: 'numeric', month: 'numeric' });
  if (sameDay(at, now)) return { key: 'today', time, date };
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  return { key: sameDay(at, tomorrow) ? 'tomorrow' : 'later', time, date };
}
