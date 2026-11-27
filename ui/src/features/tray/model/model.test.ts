/** The quick panel: the pause choices and the headline, with the priority of the tray icon. */
import { describe, expect, it } from 'vitest';
import type { TrayStatusDto } from '@/lib/contracts-tray';
import { headline } from './headline';
import { pauseUntil, untilParts, whenParts } from './pause';

function status(): TrayStatusDto {
  return {
    plans: { total: 12, enabled: 12, busy: 0, failed: 0, warnings: 0, offline: 0 },
    runs: [],
    restores: [],
    alerts: { unread: 0, unreadCritical: 0, open: 0, openCritical: 0, openWarning: 0 },
    latestAlerts: [],
    nextRuns: [],
    disk: { mounted: true, freeBytes: 1, totalBytes: 2 },
  };
}

const run = (name: string) => ({ runId: `run-${name}`, planId: name, planName: name, serverId: 's', serverName: 'web-01', kind: 'database' as const, identity: { hue: 163, source: 'accent' as const } });

describe('tray · pause choices', () => {
  const now = new Date(2026, 10, 27, 23, 30); // local time
  it('1 h, tomorrow at 08:00 local time, or until resumed', () => {
    expect(Date.parse(pauseUntil('hour', now) ?? '') - now.getTime()).toBe(3_600_000);
    const tomorrow = new Date(pauseUntil('tomorrow', now) ?? '');
    expect([tomorrow.getDate(), tomorrow.getHours(), tomorrow.getMinutes()]).toEqual([28, 8, 0]);
    expect(pauseUntil('forever', now)).toBeNull();
    // Across the year.
    const eve = new Date(pauseUntil('tomorrow', new Date(2026, 11, 31, 9)) ?? '');
    expect([eve.getFullYear(), eve.getMonth(), eve.getDate()]).toEqual([2027, 0, 1]);
  });

  it('says until when, in local time', () => {
    const at = (h: number, d = 27) => new Date(2026, 10, d, h, 0).toISOString();
    expect(untilParts({ until: at(18) }, now, 'es-ES')).toEqual({ key: 'at', time: '18:00' });
    expect(untilParts({ until: at(8, 28) }, now, 'es-ES')).toEqual({ key: 'tomorrow', time: '08:00' });
    expect(untilParts({ until: at(8, 30) }, now, 'es-ES')).toMatchObject({ key: 'date', time: '08:00', date: '30/11' });
    expect(untilParts({}, now, 'es-ES')).toEqual({ key: 'resumed' });
    expect(whenParts(at(3, 28), now, 'es-ES')).toMatchObject({ key: 'tomorrow', time: '03:00' });
    expect(whenParts(at(23), now, 'es-ES').key).toBe('today');
  });
});

describe('tray · headline', () => {
  it('copying > failed > alerts > paused > idle', () => {
    const s = status();
    expect(headline(s)).toEqual({ tone: 'ok', key: 'allGood', count: 12 });
    s.pause = { since: '2026-11-27T10:00:00Z' };
    expect(headline(s)).toMatchObject({ tone: 'paused', key: 'paused' });
    s.alerts = { ...s.alerts, open: 2, openWarning: 2 };
    expect(headline(s)).toEqual({ tone: 'warn', key: 'alerts', count: 2 });
    s.alerts = { ...s.alerts, openCritical: 1 };
    expect(headline(s).tone).toBe('err');
    s.plans = { ...s.plans, failed: 1 };
    expect(headline(s)).toEqual({ tone: 'err', key: 'failed', count: 1 });
    s.runs = [run('shop')];
    expect(headline(s)).toEqual({ tone: 'busy', key: 'copyingOne', name: 'shop' });
    s.runs = [run('shop'), run('crm')];
    expect(headline(s)).toEqual({ tone: 'busy', key: 'copying', busy: 2, total: 12 });
  });

  it('restores, live samples ahead of the read model and no tasks', () => {
    const s = status();
    s.restores = [{ restoreId: 'r', serverNames: ['web-01'], items: 2 }];
    expect(headline(s)).toEqual({ tone: 'busy', key: 'restoring', servers: 'web-01' });
    s.restores = [];
    expect(headline(s, 1)).toMatchObject({ tone: 'busy', key: 'copying' });
    s.plans = { ...s.plans, total: 0 };
    expect(headline(s)).toEqual({ tone: 'idle', key: 'noTasks' });
  });
});
