/** Formatting shared by the restore views. Pure. */
import type { TFunction } from 'i18next';
import { gapParts } from './timeline';

/** "26 nov, 03:15" (the year only when it is not this one). */
export function formatMoment(t: number | string, locale: string, now = Date.now()): string {
  const ms = typeof t === 'number' ? t : Date.parse(t);
  const sameYear = new Date(ms).getFullYear() === new Date(now).getFullYear();
  return new Intl.DateTimeFormat(locale, {
    day: 'numeric',
    month: 'short',
    ...(sameYear ? {} : { year: 'numeric' }),
    hour: '2-digit',
    minute: '2-digit',
  }).format(ms);
}

/** "mié 26" for the axis. */
export function formatAxisDay(t: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { weekday: 'short', day: 'numeric' }).format(t);
}

/** "15:00" for the hour ticks. */
export function formatAxisHour(t: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' }).format(t);
}

/** "2 días 3 h", "3 h 20 min", "45 min". */
export function formatGap(t: TFunction, seconds: number): string {
  const { days, hours, minutes } = gapParts(seconds);
  const parts: string[] = [];
  if (days > 0) parts.push(t('restore.wizard.when.days', { count: days }));
  if (hours > 0) parts.push(t('restore.wizard.when.hours', { count: hours }));
  if (days === 0 && minutes > 0) parts.push(t('restore.wizard.when.minutes', { count: minutes }));
  return parts.join(' ') || t('restore.wizard.when.minutes', { count: 0 });
}
