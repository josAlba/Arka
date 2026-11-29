/**
 * The texts of an alert (SDD §14.14) from its kind and its params, the day groups of the
 * dropdown and the tone of the bell. Pure (tests in `text.test.ts`).
 */
import type { TFunction } from 'i18next';
import type { Tone } from '@/design-system/tone';
import type { AlertDto, AlertSummaryDto, Severity } from '@/lib/contracts-alerts';
import { formatBytes, formatDateTime } from '@/lib/format';
import { permilleText } from '@/lib/space';

type T = TFunction<'alerts'>;

export interface AlertTexts {
  title: string;
  reason: string;
}

/** "26/11" (day and month of a version). */
function formatShortDay(iso: string, locale: string): string {
  return new Intl.DateTimeFormat(locale, { day: '2-digit', month: '2-digit' }).format(new Date(iso));
}

function bytes(params: Record<string, string>, key: string, locale: string): string | undefined {
  const raw = params[key];
  if (raw === undefined) return undefined;
  const n = Number(raw);
  return Number.isFinite(n) ? formatBytes(n, locale) : undefined;
}

/** Title and one-line reason of an alert, in the language of `t`. */
export function alertTexts(t: T, alert: Pick<AlertDto, 'kind' | 'params'>, locale: string): AlertTexts {
  const p = alert.params;
  const server = p.serverName || t('kind.fallback.server');
  const plan = p.planName || t('kind.fallback.plan');
  const when = (iso: string | undefined) => (iso ? formatDateTime(iso, locale) : '—');
  switch (alert.kind) {
    case 'runFailed':
      return { title: t('kind.runFailed.title', { plan, server }), reason: t('kind.runFailed.reason', { message: p.message ?? '' }) };
    case 'restoreFailed': {
      if (p.partial) {
        const failed = Number(p.failed ?? 0);
        const total = failed + Number(p.succeeded ?? 0);
        return { title: t('kind.restoreFailed.titlePartial'), reason: t('kind.restoreFailed.reasonPartial', { failed, total }) };
      }
      return { title: t('kind.restoreFailed.title'), reason: p.message ? t('kind.restoreFailed.reason', { message: p.message }) : t('kind.restoreFailed.reasonEmpty') };
    }
    case 'serverDown':
      return { title: t('kind.serverDown.title', { server }), reason: t('kind.serverDown.reason', { since: when(p.since) }) };
    case 'hostKeyChanged':
      return { title: t('kind.hostKeyChanged.title', { server }), reason: t('kind.hostKeyChanged.reason') };
    case 'destinationDisconnected':
      return { title: t('kind.destinationDisconnected.title', { name: p.destinationName ?? '' }), reason: t('kind.destinationDisconnected.reason', { since: when(p.since) }) };
    case 'destinationError':
      return { title: t('kind.destinationError.title', { name: p.destinationName ?? '' }), reason: t('kind.destinationError.reason', { message: p.message ?? '' }) };
    case 'destinationQuota':
      return {
        title: t('kind.destinationQuota.title', { name: p.destinationName ?? '' }),
        reason: t('kind.destinationQuota.reason', { used: bytes(p, 'used', locale) ?? '—', max: bytes(p, 'max', locale) ?? '—' }),
      };
    case 'copiesPending':
      return { title: t('kind.copiesPending.title', { name: p.destinationName ?? '' }), reason: t('kind.copiesPending.reason', { count: Number(p.count ?? 0) }) };
    case 'copyFailed':
      return { title: t('kind.copyFailed.title', { plan }), reason: t('kind.copyFailed.reason', { message: p.message ?? '' }) };
    case 'lowSpace': {
      const title = p.serverId ? t('kind.lowSpace.title', { server }) : t('kind.lowSpace.titleThisMac');
      const path = p.path ?? '/';
      const free = bytes(p, 'free', locale) ?? '—';
      const needed = bytes(p, 'needed', locale);
      if (needed && p.shortfallPlan) return { title, reason: t('kind.lowSpace.reasonShortfall', { plan: p.shortfallPlan, needed, free, path }) };
      const total = bytes(p, 'total', locale);
      const freeN = Number(p.free);
      const totalN = Number(p.total);
      if (total && totalN > 0 && Number.isFinite(freeN)) {
        return { title, reason: t('kind.lowSpace.reason', { percent: permilleText(Math.floor((freeN * 1000) / totalN), locale), path, free, total }) };
      }
      return { title, reason: t('kind.lowSpace.reasonFree', { free, path }) };
    }
    case 'versionDamaged':
      return p.state === 'missing'
        ? { title: t('kind.versionDamaged.titleMissing', { plan }), reason: t('kind.versionDamaged.reasonMissing') }
        : { title: t('kind.versionDamaged.title', { plan }), reason: t('kind.versionDamaged.reason') };
    case 'retentionQuota':
      return {
        title: t('kind.retentionQuota.title', { plan }),
        reason: t('kind.retentionQuota.reason', { kept: bytes(p, 'kept', locale) ?? '—', limit: bytes(p, 'limit', locale) ?? '—' }),
      };
    case 'containerProblem': {
      if (p.problem === 'dockerUnreachable') return { title: t('kind.containerProblem.titleDocker', { server }), reason: t('kind.containerProblem.dockerUnreachable', { detail: p.detail || p.reason || '' }) };
      const title = t('kind.containerProblem.title', { name: p.name ?? '', server });
      switch (p.problem) {
        case 'oom':
          return { title, reason: t('kind.containerProblem.oom') };
        case 'dead':
          return { title, reason: t('kind.containerProblem.dead') };
        case 'unhealthy':
          return { title, reason: t('kind.containerProblem.unhealthy') };
        case 'restartLoop':
          return { title, reason: t('kind.containerProblem.restartLoop', { restarts: Number(p.restarts ?? 3) }) };
        default:
          return { title, reason: t('kind.containerProblem.stopped', { code: p.code ?? '?' }) };
      }
    }
    case 'missedSchedule':
      return { title: t('kind.missedSchedule.title', { plan }), reason: t('kind.missedSchedule.reason') };
    case 'drillFailed':
      return {
        title: t('kind.drillFailed.title', { plan, date: p.versionCreatedAt ? formatShortDay(p.versionCreatedAt, locale) : '—' }),
        reason: p.message ? t('kind.drillFailed.reason', { message: p.message }) : t('kind.drillFailed.reasonEmpty'),
      };
  }
}

export type DayGroup = 'today' | 'yesterday' | 'older';

function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Hoy / Ayer / Anteriores, in local time. */
export function dayGroup(iso: string, now: number): DayGroup {
  const at = Date.parse(iso);
  const today = startOfDay(now);
  if (at >= today) return 'today';
  const yesterday = startOfDay(today - 1);
  return at >= yesterday ? 'yesterday' : 'older';
}

/** The alerts grouped by day of their last occurrence, in order (empty groups dropped). */
export function groupByDay<A extends Pick<AlertDto, 'lastAt'>>(alerts: A[], now: number): { group: DayGroup; alerts: A[] }[] {
  const order: DayGroup[] = ['today', 'yesterday', 'older'];
  return order
    .map((group) => ({ group, alerts: alerts.filter((a) => dayGroup(a.lastAt, now) === group) }))
    .filter((g) => g.alerts.length > 0);
}

/** The tone of an alert by its severity (with an icon and text, never colour alone). */
export function severityTone(severity: Severity): Tone {
  return severity === 'critical' ? 'err' : severity === 'warning' ? 'warn' : 'info';
}

/** The badge of the bell: red if some unread one is critical, amber otherwise; none at 0. */
export function bellTone(summary: Pick<AlertSummaryDto, 'unread' | 'unreadCritical'> | undefined): 'err' | 'warn' | null {
  if (!summary || summary.unread <= 0) return null;
  return summary.unreadCritical > 0 ? 'err' : 'warn';
}

/** "99+" above 99. */
export function badgeCount(n: number): string {
  return n > 99 ? '99+' : String(n);
}
