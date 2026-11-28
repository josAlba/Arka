import { describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import type { AlertDto, AlertKind } from '@/lib/contracts-alerts';
import { ALERT_KINDS } from '@/lib/contracts-alerts';
import { alertTexts, badgeCount, bellTone, dayGroup, groupByDay, severityTone } from './text';

const t = i18n.getFixedT('es', 'alerts');

function alert(kind: AlertKind, params: Record<string, string>): Pick<AlertDto, 'kind' | 'params'> {
  return { kind, params };
}

describe('alert texts', () => {
  it('every kind has a title and a reason without placeholders', () => {
    for (const kind of ALERT_KINDS) {
      const texts = alertTexts(t, alert(kind, { serverName: 'web-01', planName: 'shop', message: 'Timeout', destinationName: 'R2' }), 'es-ES');
      expect(texts.title, kind).not.toMatch(/\{\{|alerts\.|kind\./);
      expect(texts.reason, kind).not.toMatch(/\{\{|alerts\.|kind\./);
      expect(texts.title.length, kind).toBeGreaterThan(3);
    }
  });

  it('names the plan, the server and the message of a failed run', () => {
    const x = alertTexts(t, alert('runFailed', { planName: 'shop (MySQL)', serverName: 'web-01', message: 'Credenciales rechazadas' }), 'es-ES');
    expect(x.title).toBe('Copia fallida · shop (MySQL) (web-01)');
    expect(x.reason).toBe('Credenciales rechazadas');
  });

  it('low space says the percent, the path and the sizes, or why the next copy does not fit', () => {
    const x = alertTexts(t, alert('lowSpace', { serverId: 's', serverName: 'web-01', path: '/var', free: '3100000000', total: '80000000000' }), 'es-ES');
    expect(x.title).toBe('Poco espacio · web-01');
    expect(x.reason).toMatch(/^Queda un 3,8 % libre en \/var \(3,1 GB de 80 GB\)\.$/u);
    const mac = alertTexts(t, alert('lowSpace', { path: '/Volumes/B', free: '1000000000', needed: '2100000000', shortfallPlan: 'shop' }), 'es-ES');
    expect(mac.title).toBe('Poco espacio en este equipo');
    expect(mac.reason).toContain('La próxima copia de shop (~2,1 GB) no cabe');
    const ftp = alertTexts(t, alert('lowSpace', { serverId: 's', serverName: 'f', path: '~', free: '3000000000' }), 'es-ES');
    expect(ftp.reason).toBe('Quedan 3 GB libres en ~.');
  });

  it('partial restores and container problems read well', () => {
    expect(alertTexts(t, alert('restoreFailed', { partial: 'true', succeeded: '1', failed: '1' }), 'es-ES').reason).toBe('1 de 2 elementos no se han podido restaurar.');
    expect(alertTexts(t, alert('containerProblem', { name: 'shop-api', serverName: 'api-02', problem: 'restartLoop', restarts: '4' }), 'es-ES').reason).toBe('4 reinicios en 10 minutos.');
    expect(alertTexts(t, alert('containerProblem', { serverName: 'api-02', problem: 'dockerUnreachable', detail: 'denied' }), 'es-ES').title).toBe('Docker no responde en api-02');
  });
});

describe('day groups and the bell', () => {
  const now = new Date(2026, 10, 27, 10, 0, 0).getTime();
  it('splits by local day', () => {
    expect(dayGroup(new Date(2026, 10, 27, 0, 5).toISOString(), now)).toBe('today');
    expect(dayGroup(new Date(2026, 10, 26, 23, 59).toISOString(), now)).toBe('yesterday');
    expect(dayGroup(new Date(2026, 10, 25, 12, 0).toISOString(), now)).toBe('older');
    const groups = groupByDay(
      [{ lastAt: new Date(2026, 10, 27, 9).toISOString() }, { lastAt: new Date(2026, 10, 20).toISOString() }],
      now,
    );
    expect(groups.map((g) => g.group)).toEqual(['today', 'older']);
  });

  it('the badge is red with a critical unread alert, amber otherwise, absent at zero', () => {
    expect(bellTone({ unread: 3, unreadCritical: 1 })).toBe('err');
    expect(bellTone({ unread: 3, unreadCritical: 0 })).toBe('warn');
    expect(bellTone({ unread: 0, unreadCritical: 0 })).toBeNull();
    expect(bellTone(undefined)).toBeNull();
    expect(badgeCount(120)).toBe('99+');
    expect(severityTone('critical')).toBe('err');
    expect(severityTone('info')).toBe('info');
  });
});
