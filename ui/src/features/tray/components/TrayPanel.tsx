/**
 * The quick panel of the menu bar (SDD §14.15): the state in one sentence and the free space,
 * the copies and restores in progress (interpolated bars, cancel), the newest open alerts,
 * the next copies and the actions (Copiar todo ahora · Pausar copias ▸ · Abrir Arka ·
 * Ajustes). Every element has its text or `aria-label`; with reduced motion only fades.
 */
import {
  AlertTriangle,
  CheckCircle2,
  CircleArrowUp,
  CircleSlash,
  Clock3,
  ExternalLink,
  Info,
  LoaderCircle,
  PauseCircle,
  Play,
  Settings,
  X,
  XCircle,
} from 'lucide-react';
import { motion, useSpring } from 'motion/react';
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { cx } from '@/design-system/cx';
import { progressSpring, quick, reduced as reducedPreset, stagger } from '@/design-system/motion';
import { Button, IconButton, IndeterminateBar, Menu, Skeleton } from '@/design-system/primitives';
import { TONE_TEXT, type Tone } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { alertTexts, severityTone } from '@/features/alerts/model/text';
import { updateNotice } from '@/features/updates/model';
import { useNoticeText } from '@/features/updates/useNoticeText';
import type { AlertDto } from '@/lib/contracts-alerts';
import type { NotificationTargetDto } from '@/lib/contracts-ops';
import type { TrayNextRunDto, TrayRestoreDto, TrayRunDto, TrayStatusDto } from '@/lib/contracts-tray';
import { errorText } from '@/lib/errors';
import { formatBytes, formatEta, formatThroughput } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { getBackend, useCancelRestore, useCancelRun } from '@/lib/ipc';
import { usePauseSchedule, useResumeSchedule, useRunAllPlansNow, useTrayStatus } from '@/lib/ipc-tray';
import { useUpdateStatus } from '@/lib/ipc-updates';
import { progressFraction, useLiveStore } from '@/lib/live-store';
import { isPreparing, preparingSummary } from '@/lib/preparing';
import { restoreFraction, useRestoreLive } from '@/lib/restore-live';
import { IdentityMark } from '@/shell/IdentityMark';
import { headline, type Headline, type HeadlineTone } from '../model/headline';
import { pauseUntil, untilParts, whenParts, type PauseChoice } from '../model/pause';

const HEADLINE_TONE: Record<HeadlineTone, Tone> = {
  busy: 'ok',
  ok: 'ok',
  err: 'err',
  warn: 'warn',
  paused: 'neutral',
  idle: 'off',
};

function HeadlineIcon({ tone, reduced }: { tone: HeadlineTone; reduced: boolean }) {
  const props = { size: 18, 'aria-hidden': true } as const;
  switch (tone) {
    case 'busy':
      return <LoaderCircle {...props} className={reduced ? undefined : 'loop-spin'} />;
    case 'err':
      return <XCircle {...props} />;
    case 'warn':
      return <AlertTriangle {...props} />;
    case 'paused':
      return <PauseCircle {...props} />;
    case 'idle':
      return <CircleSlash {...props} />;
    case 'ok':
      return <CheckCircle2 {...props} />;
  }
}

/** Opens the main window at `target` (and closes the panel). */
function openMain(target?: NotificationTargetDto): void {
  void getBackend().openMainWindow(target);
}

export function TrayPanel() {
  const { t } = useTranslation('tray');
  const status = useTrayStatus();
  const { reduced } = useMotionPreference();
  return (
    <motion.section
      aria-label={t('panel.label')}
      data-testid="tray-panel"
      initial={{ opacity: 0, y: reduced ? 0 : -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : quick}
      className="flex w-[360px] flex-col bg-bg-1 text-fg-1"
    >
      {status.data ? (
        <PanelBody status={status.data} />
      ) : status.isError ? (
        <p role="alert" className="p-4 text-sm text-err">
          {t('panel.error')}
        </p>
      ) : (
        <div className="flex flex-col gap-3 p-4" aria-busy="true" aria-label={t('panel.loading')}>
          <Skeleton className="h-6 w-2/3" />
          <Skeleton className="h-4 w-1/3" />
          <Skeleton className="h-16 w-full" />
        </div>
      )}
    </motion.section>
  );
}

function headlineText(t: ReturnType<typeof useTranslation<'tray'>>['t'], h: Headline, until: string): string {
  switch (h.key) {
    case 'copyingOne':
      return t('panel.headline.copyingOne', { name: h.name });
    case 'copying':
      return t('panel.headline.copying', { busy: h.busy, total: h.total });
    case 'restoring':
      return t('panel.headline.restoring', { servers: h.servers });
    case 'restoringMany':
      return t('panel.headline.restoringMany', { count: h.count });
    case 'failed':
      return t('panel.headline.failed', { count: h.count });
    case 'alerts':
      return t('panel.headline.alerts', { count: h.count });
    case 'paused':
      return t('panel.headline.paused', { until });
    case 'noTasks':
      return t('panel.headline.noTasks');
    case 'allGood':
      return t('panel.headline.allGood', { count: h.count });
  }
}

function PanelBody({ status }: { status: TrayStatusDto }) {
  const { t } = useTranslation('tray');
  const locale = useLocale();
  const now = useNow(30_000);
  const { reduced } = useMotionPreference();
  const liveRuns = useLiveStore((s) => Object.keys(s.progressByPlan).length);
  const h = headline(status, liveRuns);
  const tone = HEADLINE_TONE[h.tone];
  const untilText = useMemo(() => {
    if (!status.pause) return '';
    const u = untilParts(status.pause, new Date(now), locale);
    return t(`panel.until.${u.key}`, { time: u.time ?? '', date: u.date ?? '' });
  }, [status.pause, now, locale, t]);
  const pausedLine = status.pause && h.key !== 'paused' ? t('panel.headline.paused', { until: untilText }) : null;

  return (
    <div className="flex flex-col">
      <header className="flex items-start gap-3 px-4 pt-4 pb-3">
        <span className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-full bg-hover" style={{ color: TONE_TEXT[tone] }} data-tone={h.tone}>
          <HeadlineIcon tone={h.tone} reduced={reduced} />
        </span>
        <div className="min-w-0 flex-1">
          <h1 className="truncate text-lg font-semibold" data-testid="tray-headline">
            {headlineText(t, h, untilText)}
          </h1>
          <p className="tnum mt-0.5 truncate text-xs text-fg-2" data-testid="tray-disk">
            {status.disk.mounted ? t('panel.disk.free', { free: formatBytes(status.disk.freeBytes, locale) }) : t('panel.disk.unmounted')}
          </p>
          {pausedLine && (
            <p className="mt-1 inline-flex items-center gap-1.5 text-xs text-fg-2">
              <PauseCircle size={12} aria-hidden />
              {pausedLine}
            </p>
          )}
        </div>
      </header>

      {(status.runs.length > 0 || status.restores.length > 0) && (
        <Group title={t('panel.active.title')} testId="tray-active">
          {status.runs.map((run, i) => (
            <Appear key={run.runId} index={i}>
              <RunRow run={run} />
            </Appear>
          ))}
          {status.restores.map((r, i) => (
            <Appear key={r.restoreId} index={status.runs.length + i}>
              <RestoreRow restore={r} />
            </Appear>
          ))}
        </Group>
      )}

      {status.latestAlerts.length > 0 && (
        <Group
          title={t('panel.alerts.title')}
          testId="tray-alerts"
          action={
            <button type="button" className="rounded-sm px-1 text-xs font-medium text-info hover:underline" onClick={() => openMain({ kind: 'alerts' })}>
              {t('panel.alerts.viewAll')}
            </button>
          }
        >
          {status.latestAlerts.map((a, i) => (
            <Appear key={a.id} index={i}>
              <AlertRow alert={a} />
            </Appear>
          ))}
        </Group>
      )}

      <UpdateRow />

      <Group title={t('panel.next.title')} testId="tray-next">
        {status.nextRuns.length === 0 ? (
          <p className="px-4 py-1 text-sm text-fg-3">{t('panel.next.none')}</p>
        ) : (
          status.nextRuns.map((n, i) => (
            <Appear key={n.planId} index={i}>
              <NextRow next={n} now={now} />
            </Appear>
          ))
        )}
      </Group>

      <Actions paused={status.pause !== undefined} />
    </div>
  );
}

/** "Arka 0.7.0 disponible" (SDD §16.3): the details and the buttons are in Ajustes. */
function UpdateRow() {
  const { t } = useTranslation('updates');
  const notice = updateNotice(useUpdateStatus().data);
  const textOf = useNoticeText();
  if (!notice) return null;
  const text = textOf(notice);
  return (
    <div className="flex items-center gap-3 border-t border-border-1 px-4 py-2" data-testid="tray-update">
      <CircleArrowUp size={16} className="shrink-0 text-ok" aria-hidden />
      <p className="tnum min-w-0 flex-1 truncate text-sm">{text}</p>
      <Button size="sm" variant="ghost" aria-label={t('pill.open', { text })} onClick={() => openMain({ kind: 'updates' })}>
        {t('tray.view')}
      </Button>
    </div>
  );
}

function Group({ title, action, testId, children }: { title: string; action?: ReactNode; testId: string; children: ReactNode }) {
  return (
    <section className="border-t border-border-1 py-2" data-testid={testId} aria-label={title}>
      <div className="flex h-7 items-center justify-between px-4">
        <h2 className="text-2xs font-semibold tracking-wide text-fg-3 uppercase">{title}</h2>
        {action}
      </div>
      <div className="flex flex-col">{children}</div>
    </section>
  );
}

/** Rows enter staggered (`stagger`); with reduced motion, a fade. */
function Appear({ index, children }: { index: number; children: ReactNode }) {
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      initial={{ opacity: 0, y: reduced ? 0 : 3 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...quick, delay: Math.min(index, stagger.listMax) * stagger.list }}
    >
      {children}
    </motion.div>
  );
}

function Bar({ fraction, label }: { fraction: number; label: string }) {
  const { reduced } = useMotionPreference();
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);
  return (
    <span
      className="block h-1.5 overflow-hidden rounded-full bg-hover"
      role="progressbar"
      aria-valuenow={Math.round(fraction * 100)}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-label={label}
    >
      <motion.span className="block h-full origin-left rounded-full transfer-fill" style={{ scaleX: bar }} />
    </span>
  );
}

function RunRow({ run }: { run: TrayRunDto }) {
  const { t } = useTranslation('tray');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const progress = useLiveStore((s) => s.progressByPlan[run.planId]);
  const cancelling = useLiveStore((s) => s.cancelling[run.planId] === true);
  const cancel = useCancelRun();
  const fraction = progress ? progressFraction(progress) : 0;
  const pct = Math.round(fraction * 100);
  const preparing = progress !== undefined && isPreparing(progress);
  const detail = !progress
    ? t('panel.active.waiting')
    : preparing
      ? preparingSummary(tt, progress, locale)
      : [tt(`phase.${progress.phase}`), formatThroughput(progress.throughputBps, locale), progress.etaS !== undefined ? formatEta(progress.etaS) : null]
          .filter(Boolean)
          .join(' · ');
  return (
    <div className="flex items-center gap-3 px-4 py-1.5" data-testid={`tray-run-${run.planId}`}>
      <IdentityMark identity={run.identity} size={22} />
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline justify-between gap-2 text-sm">
          <span className="truncate font-medium">
            {run.planName} <span className="font-normal text-fg-3">· {run.serverName}</span>
          </span>
          {!preparing && <span className="num shrink-0 text-xs font-medium">{pct} %</span>}
        </div>
        {preparing ? <IndeterminateBar label={`${run.planName}: ${detail}`} /> : <Bar fraction={fraction} label={`${run.planName} ${pct} %`} />}
        <p className="tnum mt-1 truncate text-2xs text-fg-3">{cancelling ? t('panel.active.cancelling') : detail}</p>
      </div>
      <IconButton size="sm" tooltip={false} label={t('panel.active.cancel', { name: run.planName })} icon={<X size={14} />} disabled={cancelling} onClick={() => cancel.mutate(run.runId)} />
    </div>
  );
}

function RestoreRow({ restore }: { restore: TrayRestoreDto }) {
  const { t } = useTranslation('tray');
  const items = useRestoreLive(useShallow((s) => Object.values(s.progressByItem).filter((p) => p.restoreId === restore.restoreId)));
  const cancelling = useRestoreLive((s) => s.jobs[restore.restoreId]?.cancelling === true);
  const cancel = useCancelRestore();
  const fraction = items.length > 0 ? items.reduce((sum, p) => sum + restoreFraction(p), 0) / items.length : 0;
  const title = restore.serverNames.length > 0 ? restore.serverNames.join(', ') : t('panel.active.restore');
  return (
    <div className="flex items-center gap-3 px-4 py-1.5" data-testid={`tray-restore-${restore.restoreId}`}>
      <span className="grid size-[22px] shrink-0 place-items-center rounded-full bg-hover text-info">
        <Clock3 size={13} aria-hidden />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline justify-between gap-2 text-sm">
          <span className="truncate font-medium">
            {t('panel.active.restore')} <span className="font-normal text-fg-3">· {title}</span>
          </span>
          <span className="num shrink-0 text-xs font-medium">{Math.round(fraction * 100)} %</span>
        </div>
        <Bar fraction={fraction} label={`${t('panel.active.restore')} ${title}`} />
        <p className="mt-1 truncate text-2xs text-fg-3">
          {cancelling ? t('panel.active.cancelling') : t('panel.active.restoreItems', { count: restore.items })}
        </p>
      </div>
      <IconButton size="sm" tooltip={false} label={t('panel.active.cancelRestore')} icon={<X size={14} />} disabled={cancelling} onClick={() => cancel.mutate(restore.restoreId)} />
    </div>
  );
}

function AlertRow({ alert }: { alert: AlertDto }) {
  const { t } = useTranslation('tray');
  const { t: ta } = useTranslation('alerts');
  const locale = useLocale();
  const { title, reason } = alertTexts(ta, alert, locale);
  const tone = severityTone(alert.severity);
  const Icon = tone === 'err' ? XCircle : tone === 'warn' ? AlertTriangle : Info;
  return (
    <div className="flex items-center gap-3 px-4 py-1.5" data-testid={`tray-alert-${alert.id}`}>
      <Icon size={16} style={{ color: TONE_TEXT[tone] }} aria-label={ta(`severity.${alert.severity}`)} className="shrink-0" />
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm">{title}</p>
        {reason && <p className="truncate text-2xs text-fg-3">{reason}</p>}
      </div>
      <Button size="sm" variant="ghost" aria-label={t('panel.alerts.viewAria', { title })} onClick={() => openMain({ kind: 'alert', alertId: alert.id })}>
        {t('panel.alerts.view')}
      </Button>
    </div>
  );
}

function NextRow({ next, now }: { next: TrayNextRunDto; now: number }) {
  const { t } = useTranslation('tray');
  const locale = useLocale();
  const w = whenParts(next.at, new Date(now), locale);
  const when = t(`panel.next.${w.key}`, { time: w.time, date: w.date });
  return (
    <div className="flex items-center gap-3 px-4 py-1" aria-label={t('panel.next.aria', { name: next.planName, server: next.serverName, when })}>
      <IdentityMark identity={next.identity} size={18} variant="soft" />
      <span className="min-w-0 flex-1 truncate text-sm">
        {next.planName} <span className="text-fg-3">· {next.serverName}</span>
      </span>
      <span className="tnum shrink-0 text-xs text-fg-2">{when}</span>
    </div>
  );
}

function Actions({ paused }: { paused: boolean }) {
  const { t } = useTranslation('tray');
  const { t: tt } = useTranslation();
  const runAll = useRunAllPlansNow();
  const pause = usePauseSchedule();
  const resume = useResumeSchedule();
  const [note, setNote] = useState<string | null>(null);
  const fail = (e: unknown) => setNote(t('panel.actions.failed', { message: errorText(tt, e) }));
  const choose = (choice: PauseChoice) => pause.mutate(pauseUntil(choice, new Date()), { onError: fail });
  return (
    <footer className="flex flex-col gap-2 border-t border-border-1 p-3">
      <div className="flex gap-2">
        <Button
          variant="primary"
          className="flex-1 justify-center"
          icon={<Play size={14} />}
          disabled={runAll.isPending}
          onClick={() =>
            runAll.mutate(undefined, {
              onSuccess: (n) => setNote(n > 0 ? t('panel.actions.runAllDone', { count: n }) : t('panel.actions.runAllNone')),
              onError: fail,
            })
          }
        >
          {t('panel.actions.runAll')}
        </Button>
        {paused ? (
          <Button variant="secondary" className="flex-1 justify-center" icon={<Play size={14} />} onClick={() => resume.mutate(undefined, { onError: fail })}>
            {t('panel.actions.resume')}
          </Button>
        ) : (
          <Menu
            align="end"
            trigger={
              <Button variant="secondary" className="flex-1 justify-center" icon={<PauseCircle size={14} />} aria-label={t('panel.actions.pauseMenu')} data-testid="tray-pause">
                {t('panel.actions.pause')} ▸
              </Button>
            }
            items={[
              { key: 'hour', label: t('panel.actions.pauseHour'), onSelect: () => choose('hour') },
              { key: 'tomorrow', label: t('panel.actions.pauseTomorrow'), onSelect: () => choose('tomorrow') },
              { key: 'forever', label: t('panel.actions.pauseForever'), onSelect: () => choose('forever') },
            ]}
          />
        )}
      </div>
      <div className="flex gap-2">
        <Button variant="ghost" className="flex-1 justify-center" icon={<ExternalLink size={14} />} onClick={() => openMain()}>
          {t('panel.actions.open')}
        </Button>
        <Button variant="ghost" className="flex-1 justify-center" icon={<Settings size={14} />} onClick={() => openMain({ kind: 'settings' })}>
          {t('panel.actions.settings')}
        </Button>
      </div>
      {note && (
        <p role="status" className={cx('text-center text-xs text-fg-2')}>
          {note}
        </p>
      )}
    </footer>
  );
}
