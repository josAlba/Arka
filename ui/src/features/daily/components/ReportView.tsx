/**
 * Registro → Informe (SDD §10.14): the report of the last day, week or month — copies,
 * failures, tasks without a recent correct copy, space and its growth, servers low on space,
 * open alerts and verification — and "Exportar a HTML".
 */
import { AlertTriangle, CheckCircle2, Clock4, Download, FlaskConical, HardDrive, ShieldCheck, XCircle } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Segmented, Skeleton } from '@/design-system/primitives';
import type { ReportPeriod, WeeklyReportDto } from '@/lib/contracts-daily';
import { errorText } from '@/lib/errors';
import { formatBytes, formatDateTime, formatDuration, formatShortDate } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useExportReportHtml, useWeeklyReport } from '@/lib/ipc-daily';
import { LoadError } from '@/shell/LoadError';
import { useToasts } from '@/shell/toasts';

type PeriodKey = 'day' | 'week' | 'month';
const SPAN: Record<PeriodKey, number> = { day: 86_400_000, week: 7 * 86_400_000, month: 30 * 86_400_000 };

export function ReportView() {
  const { t } = useTranslation('daily');
  const [key, setKey] = useState<PeriodKey>('week');
  // The period ends when the view opened (to the minute): a stable query key.
  const [to] = useState(() => Math.floor(Date.now() / 60_000) * 60_000);
  const period = useMemo<ReportPeriod>(() => ({ from: new Date(to - SPAN[key]).toISOString(), to: new Date(to).toISOString() }), [key, to]);
  const report = useWeeklyReport(period);
  const exporter = useExportReportHtml();
  const toast = useToasts((s) => s.push);
  const { t: tt } = useTranslation();
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-y-auto px-4 py-5" data-testid="report-view">
      <div className="flex items-center justify-between gap-4">
        <Segmented<PeriodKey>
          label={t('report.title')}
          value={key}
          onChange={setKey}
          options={(['day', 'week', 'month'] as const).map((k) => ({ value: k, label: t(`report.periods.${k}`) }))}
        />
        <Button
          size="sm"
          icon={<Download size={13} aria-hidden />}
          disabled={exporter.isPending}
          onClick={() =>
            exporter.mutate(period, {
              onSuccess: (path) => path && toast({ tone: 'ok', text: t('report.exported', { path }) }),
              onError: (e) => toast({ tone: 'err', text: errorText(tt, e) }),
            })
          }
        >
          {t('report.export')}
        </Button>
      </div>
      {report.data ? (
        <ReportBody report={report.data} />
      ) : report.isError ? (
        <LoadError error={report.error} onRetry={() => void report.refetch()} />
      ) : (
        <div className="mt-5 flex flex-col gap-3">
          <Skeleton className="h-24" />
          <Skeleton className="h-48" />
        </div>
      )}
    </div>
  );
}

function ReportBody({ report }: { report: WeeklyReportDto }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const r = report.runs;
  const card = 'rounded-md border border-border-1 bg-bg-2 p-4 shadow-node';
  return (
    <div className="mt-5 flex flex-col gap-5">
      <header className="flex items-baseline justify-between">
        <div>
          <h2 className="text-lg font-semibold text-fg-1">{t('report.title')}</h2>
          <p className="text-xs text-fg-3">
            {report.host} · {t('report.period', { from: formatShortDate(report.from, locale), to: formatShortDate(report.to, locale) })}
          </p>
        </div>
        <span
          className={report.allGood ? 'inline-flex items-center gap-1.5 rounded-full bg-tint-ok px-3 py-1 text-xs font-medium text-ok' : 'inline-flex items-center gap-1.5 rounded-full bg-tint-warn px-3 py-1 text-xs font-medium text-warn'}
        >
          {report.allGood ? <CheckCircle2 size={13} aria-hidden /> : <AlertTriangle size={13} aria-hidden />}
          {t(report.allGood ? 'report.allGood' : 'report.review')}
        </span>
      </header>
      <dl className="grid grid-cols-3 gap-3">
        <Kpi icon={<CheckCircle2 size={15} className="text-ok" aria-hidden />} label={t('report.succeeded')} value={String(r.succeeded + r.warnings)} note={r.warnings > 0 ? t('report.warnings', { count: r.warnings }) : undefined} />
        <Kpi icon={<XCircle size={15} className={r.failed > 0 ? 'text-err' : 'text-fg-3'} aria-hidden />} label={t('report.failed')} value={String(r.failed)} />
        <Kpi icon={<HardDrive size={15} className="text-info" aria-hidden />} label={t('report.stored')} value={formatBytes(r.storedBytes, locale)} />
      </dl>
      {report.failures.length > 0 && (
        <section className={card} aria-labelledby="report-failures">
          <h3 id="report-failures" className="mb-2 flex items-center gap-2 text-sm font-semibold text-fg-1">
            <XCircle size={14} className="text-err" aria-hidden />
            {t('report.failures')}
          </h3>
          <ul className="divide-y divide-border-1">
            {report.failures.map((f) => (
              <li key={f.planId} className="flex items-center justify-between py-2 text-sm">
                <span className="text-fg-1">
                  {f.planName} <span className="text-fg-3">· {f.serverName}</span>
                </span>
                <span className="text-xs text-fg-2">{t('report.failuresRow', { count: f.failures, date: formatDateTime(f.lastAt, locale) })}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {report.stale.length > 0 && (
        <section className={card} aria-labelledby="report-stale">
          <h3 id="report-stale" className="mb-2 flex items-center gap-2 text-sm font-semibold text-fg-1">
            <Clock4 size={14} className="text-warn" aria-hidden />
            {t('report.stale')}
          </h3>
          <ul className="divide-y divide-border-1">
            {report.stale.map((s) => (
              <li key={s.planId} className="flex items-center justify-between py-2 text-sm">
                <span className="text-fg-1">
                  {s.planName} <span className="text-fg-3">· {s.serverName}</span>
                </span>
                <span className="text-xs text-fg-2">
                  {t('report.lastSuccess', { date: s.lastSuccessAt ? formatDateTime(s.lastSuccessAt, locale) : t('report.never') })} ·{' '}
                  {t('report.every', { span: formatDuration(s.everySecs * 1000, locale) })}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className={card} aria-labelledby="report-storage">
        <h3 id="report-storage" className="mb-2 flex items-center gap-2 text-sm font-semibold text-fg-1">
          <HardDrive size={14} className="text-fg-2" aria-hidden />
          {t('report.storage')}
        </h3>
        <ul className="divide-y divide-border-1">
          {report.storage.map((s) => (
            <li key={s.name} className="flex items-center justify-between py-2 text-sm">
              <span className="text-fg-1">{s.name}</span>
              <span className="num text-xs text-fg-2">
                {formatBytes(s.usedBytes, locale)} · {t('report.growth', { value: `${s.growthBytes >= 0 ? '+' : '−'}${formatBytes(Math.abs(s.growthBytes), locale)}` })}
                {s.freeBytes !== undefined && ` · ${t('report.free', { value: formatBytes(s.freeBytes, locale) })}`}
              </span>
            </li>
          ))}
        </ul>
        {report.lowSpace.length > 0 && (
          <>
            <h4 className="mt-3 mb-1 text-xs font-medium text-fg-2">{t('report.lowSpace')}</h4>
            <ul>
              {report.lowSpace.map((s) => (
                <li key={`${s.subject}${s.path}`} className={s.level === 'critical' ? 'flex items-center gap-1.5 py-1 text-xs text-err' : 'flex items-center gap-1.5 py-1 text-xs text-warn'}>
                  <AlertTriangle size={12} aria-hidden />
                  {s.subject} · <span className="font-mono">{s.path}</span> · {t('report.free', { value: s.freeBytes !== undefined ? formatBytes(s.freeBytes, locale) : '—' })}
                </li>
              ))}
            </ul>
          </>
        )}
      </section>
      {report.alerts.length > 0 && (
        <section className={card} aria-labelledby="report-alerts">
          <h3 id="report-alerts" className="mb-2 flex items-center gap-2 text-sm font-semibold text-fg-1">
            <AlertTriangle size={14} className="text-warn" aria-hidden />
            {t('report.alerts')}
          </h3>
          <ul>
            {report.alerts.map((a) => (
              <li key={a.title} className="flex items-center justify-between py-1.5 text-sm">
                <span className={a.severity === 'critical' ? 'text-err' : a.severity === 'warning' ? 'text-warn' : 'text-fg-1'}>{a.title}</span>
                <span className="text-xs text-fg-3">{t('report.alertCount', { count: a.count })}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section className={card} aria-labelledby="report-verification">
        <h3 id="report-verification" className="mb-1 flex items-center gap-2 text-sm font-semibold text-fg-1">
          <ShieldCheck size={14} className="text-ok" aria-hidden />
          {t('report.verification')}
        </h3>
        <p className="text-sm text-fg-2">
          {t('report.verificationText', { passes: report.verification.passes, damaged: report.verification.damaged, now: report.verification.damagedNow })}
        </p>
      </section>
      <DrillsSection report={report} />
    </div>
  );
}

/** The restore drills of the period (SDD §10.11). */
function DrillsSection({ report }: { report: WeeklyReportDto }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const d = report.drills;
  const any = d.passed + d.failed + d.skipped > 0;
  const card = 'rounded-md border border-border-1 bg-bg-2 p-4 shadow-node';
  return (
    <section className={card} aria-labelledby="report-drills" data-testid="report-drills">
      <h3 id="report-drills" className="mb-1 flex items-center gap-2 text-sm font-semibold text-fg-1">
        <FlaskConical size={14} className={d.failed > 0 ? 'text-err' : 'text-ok'} aria-hidden />
        {t('report.drills')}
      </h3>
      {any ? (
        <>
          <p className="text-sm text-fg-2">{t('report.drillsText', { passed: d.passed, failed: d.failed, skipped: d.skipped })}</p>
          {d.reduced > 0 && <p className="text-xs text-fg-3">{t('report.drillsReduced', { count: d.reduced })}</p>}
          {d.failures.length > 0 && (
            <ul className="mt-2">
              {d.failures.map((f) => (
                <li key={`${f.planId}-${f.at}`} className="py-1 text-sm">
                  <span className="text-err">{t('report.drillFailure', { plan: f.planName, server: f.serverName, date: formatShortDate(f.versionCreatedAt, locale) })}</span>
                  <span className="block text-xs text-fg-3">{f.reason}</span>
                </li>
              ))}
            </ul>
          )}
        </>
      ) : (
        <p className="text-sm text-fg-3">{t('report.drillsNone')}</p>
      )}
    </section>
  );
}

function Kpi({ icon, label, value, note }: { icon: React.ReactNode; label: string; value: string; note?: string | undefined }) {
  return (
    <div className="rounded-md border border-border-1 bg-bg-2 p-4 shadow-node">
      <dt className="flex items-center gap-1.5 text-xs text-fg-3">
        {icon}
        {label}
      </dt>
      <dd className="num mt-1 text-2xl font-semibold text-fg-1">{value}</dd>
      {note && <p className="text-xs text-warn">{note}</p>}
    </div>
  );
}
