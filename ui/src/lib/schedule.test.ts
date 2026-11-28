import { describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import {
  describeSchedule,
  draftToSchedule,
  firesBetween,
  nextFires,
  parseCron,
  scheduleToDraft,
  validateSchedule,
} from './schedule';

// Local-time instants (cron runs in the Mac's local time).
const at = (y: number, m: number, d: number, h = 0, mi = 0) => new Date(y, m - 1, d, h, mi).getTime();
const NOW = at(2026, 11, 26, 12, 0); // Thursday
const t = i18n.getFixedT('es');
const tEn = i18n.getFixedT('en');

describe('parseCron', () => {
  it('parses lists, ranges and steps', () => {
    const spec = parseCron('*/15 8-10 * * 1,3,5');
    if (typeof spec === 'string') throw new Error(spec);
    expect([...spec.minutes]).toEqual([0, 15, 30, 45]);
    expect([...spec.hours]).toEqual([8, 9, 10]);
    expect([...spec.weekdays]).toEqual([1, 3, 5]);
  });
  it('maps day-of-week 7 to Sunday', () => {
    const spec = parseCron('0 2 * * 7');
    if (typeof spec === 'string') throw new Error(spec);
    expect([...spec.weekdays]).toEqual([0]);
  });
  it('rejects bad expressions', () => {
    expect(parseCron('0 3 * *')).toBe('fields');
    expect(parseCron('61 3 * * *')).toBe('range');
    expect(parseCron('a 3 * * *')).toBe('syntax');
  });
});

describe('nextFires', () => {
  it('returns the next 5 daily fires', () => {
    const fires = nextFires({ kind: 'cron', expression: '15 3 * * *' }, NOW, 5);
    expect(fires).toEqual([27, 28, 29, 30].map((d) => at(2026, 11, d, 3, 15)).concat(at(2026, 12, 1, 3, 15)));
  });
  it('skips to the chosen weekdays', () => {
    const fires = nextFires({ kind: 'cron', expression: '0 2 * * 1,5' }, NOW, 3);
    expect(fires).toEqual([at(2026, 11, 27, 2), at(2026, 11, 30, 2), at(2026, 12, 4, 2)]);
  });
  it('anchors interval schedules', () => {
    const fires = nextFires({ kind: 'interval', everyMinutes: 360 }, NOW, 2, NOW - 30 * 60_000);
    expect(fires).toEqual([NOW + 330 * 60_000, NOW + 690 * 60_000]);
  });
  it('is empty for manual tasks', () => {
    expect(nextFires({ kind: 'manual' }, NOW, 5)).toEqual([]);
  });
  it('lists every fire of a window', () => {
    expect(firesBetween({ kind: 'cron', expression: '0 4 * * *' }, at(2026, 11, 1), at(2026, 11, 8))).toHaveLength(7);
  });
});

describe('validateSchedule', () => {
  it('enforces the 5-minute minimum separation', () => {
    expect(validateSchedule({ kind: 'cron', expression: '*/2 * * * *' }, NOW)).toBe('tooFrequent');
    expect(validateSchedule({ kind: 'cron', expression: '*/5 * * * *' }, NOW)).toBeNull();
    expect(validateSchedule({ kind: 'interval', everyMinutes: 4 }, NOW)).toBe('tooFrequent');
  });
  it('reports syntax and impossible dates', () => {
    expect(validateSchedule({ kind: 'cron', expression: '0 3 * *' }, NOW)).toBe('fields');
    expect(validateSchedule({ kind: 'cron', expression: '0 3 31 2 *' }, NOW)).toBe('never');
  });
});

describe('visual picker ↔ schedule', () => {
  it('round-trips days + time', () => {
    const s = draftToSchedule({ mode: 'weekly', days: [5, 1, 3], hour: 2, minute: 30 });
    expect(s).toEqual({ kind: 'cron', expression: '30 2 * * 1,3,5' });
    expect(scheduleToDraft(s)).toEqual({ mode: 'weekly', days: [1, 3, 5], hour: 2, minute: 30 });
  });
  it('treats every day as *', () => {
    expect(draftToSchedule({ mode: 'weekly', days: [1, 2, 3, 4, 5, 6, 7], hour: 3, minute: 15 })).toEqual({ kind: 'cron', expression: '15 3 * * *' });
    expect(scheduleToDraft({ kind: 'cron', expression: '0 1 * * 0' })).toEqual({ mode: 'weekly', days: [7], hour: 1, minute: 0 });
  });
  it('keeps advanced crons as cron', () => {
    expect(scheduleToDraft({ kind: 'cron', expression: '0 3 1 * *' })).toEqual({ mode: 'cron', expression: '0 3 1 * *' });
  });
});

describe('describeSchedule', () => {
  it('reads like a sentence (es)', () => {
    expect(describeSchedule({ kind: 'cron', expression: '15 3 * * *' }, t, 'es')).toBe('Cada día a las 03:15');
    expect(describeSchedule({ kind: 'cron', expression: '0 2 * * 1-5' }, t, 'es')).toBe('Cron 0 2 * * 1-5');
    expect(describeSchedule({ kind: 'cron', expression: '0 2 * * 1,2,3,4,5' }, t, 'es')).toBe('De lunes a viernes a las 02:00');
    expect(describeSchedule({ kind: 'cron', expression: '0 2 * * 0' }, t, 'es')).toBe('Cada domingo a las 02:00');
    expect(describeSchedule({ kind: 'cron', expression: '0 9 * * 1,3,5' }, t, 'es')).toBe('Lunes, miércoles y viernes a las 09:00');
    expect(describeSchedule({ kind: 'cron', expression: '0 * * * *' }, t, 'es')).toBe('Cada hora, en el minuto 00');
    expect(describeSchedule({ kind: 'interval', everyMinutes: 360 }, t, 'es')).toBe('Cada 6 horas');
    expect(describeSchedule({ kind: 'interval', everyMinutes: 90 }, t, 'es')).toBe('Cada 90 minutos');
    expect(describeSchedule({ kind: 'manual' }, t, 'es')).toBe('Solo manual');
  });
  it('is translated (en)', () => {
    expect(describeSchedule({ kind: 'cron', expression: '0 4 * * *' }, tEn, 'en')).toBe('Every day at 04:00');
    expect(describeSchedule({ kind: 'cron', expression: '0 2 * * 6,0' }, tEn, 'en')).toBe('Saturdays and Sundays at 02:00');
    expect(describeSchedule({ kind: 'interval', everyMinutes: 60 }, tEn, 'en')).toBe('Every hour');
  });
});

describe('croner parity (the backend validates with croner)', () => {
  it('accepts weekday and month names, ? and @nicknames like the backend', () => {
    expect(validateSchedule({ kind: 'cron', expression: '0 3 * * MON-FRI' }, NOW)).toBeNull();
    expect(validateSchedule({ kind: 'cron', expression: '0 3 * jan,jul sun' }, NOW)).toBeNull();
    expect(validateSchedule({ kind: 'cron', expression: '0 3 ? * *' }, NOW)).toBeNull();
    expect(validateSchedule({ kind: 'cron', expression: '@daily' }, NOW)).toBeNull();
  });
  it('fires names exactly like their numbers', () => {
    expect(nextFires({ kind: 'cron', expression: '0 2 * * MON,FRI' }, NOW, 3)).toEqual(
      nextFires({ kind: 'cron', expression: '0 2 * * 1,5' }, NOW, 3),
    );
    expect(nextFires({ kind: 'cron', expression: '0 0 1 DEC *' }, NOW, 1)).toEqual([at(2026, 12, 1)]);
    expect(nextFires({ kind: 'cron', expression: '@weekly' }, NOW, 1)).toEqual([at(2026, 11, 29)]);
  });
  it('still rejects unknown words', () => {
    expect(parseCron('0 3 * * FOO')).toBe('syntax');
  });
});

describe('describeSchedule — hourly steps', () => {
  it('does not call "every 7 hours" a cron that restarts at midnight (0, 7, 14, 21)', () => {
    expect(describeSchedule({ kind: 'cron', expression: '0 */7 * * *' }, t, 'es')).toBe('Cron 0 */7 * * *');
    expect(describeSchedule({ kind: 'cron', expression: '0 */6 * * *' }, t, 'es')).toBe(t('schedule.summary.hourlyAt', { count: 6, minute: '00' }));
  });
});

describe('«Al conectarlo» (SDD §6.3.1)', () => {
  it('has no fire times and is valid', () => {
    const s = { kind: 'whenConnected' as const, minIntervalHours: 12 };
    expect(nextFires(s, Date.now(), 5)).toEqual([]);
    expect(validateSchedule(s, Date.now())).toBeNull();
  });
});
