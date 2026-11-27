/**
 * The job the Restore screen follows once started (in place of the wizard): while it runs, a
 * card per item with its bar (identity colour of the server), the pipeline of phases with the
 * current one lit, MB/s and what remains; then the RESULT: a card per item with the rows or
 * files restored, skipped, warnings and duration, the link to the log and, if there was a
 * safety backup, "Deshacer: restaurar la copia previa".
 */
import { Check, CircleAlert, Database, Folder, LoaderCircle, Plus, RotateCcw, ScrollText, ShieldCheck, TriangleAlert, Workflow, X } from 'lucide-react';
import { AnimatePresence, motion, useSpring } from 'motion/react';
import { useEffect, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useShallow } from 'zustand/react/shallow';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { celebrate, progressSpring, quick, reduced as reducedPreset, smooth, spring, stagger } from '@/design-system/motion';
import { Badge, Button, Skeleton } from '@/design-system/primitives';
import type { IdentityTones } from '@/design-system/identity';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RestoreDetailDto, RestoreItemDto, RestoreProgressDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes, formatDuration, formatEta, formatNumber, formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCancelRestore, useRestoreDetail, useServers } from '@/lib/ipc';
import { restoreFraction, TERMINAL_RESTORE, useRestoreLive } from '@/lib/restore-live';
import { useToasts } from '@/shell/toasts';
import '../restore.css';
import { ITEM_STATE_TONE, phasesOf, RESTORE_PHASE_COLOR } from '../model/phases';
import { useRestoreUi } from '../store';
import { itemTitle, targetText } from './labels';

export function JobView({ restoreId }: { restoreId: string }) {
  const { t } = useTranslation();
  const q = useRestoreDetail(restoreId);
  const servers = useServers();
  const detail = q.data;
  const serverId = detail?.summary.servers[0]?.id;
  const server = servers.data?.find((s) => s.id === serverId);
  const tones = useIdentityTones(server?.identity.hue);
  const live = useRestoreLive((s) => s.jobs[restoreId]);
  const progress = useRestoreLive(useShallow((s) => Object.values(s.progressByItem).filter((p) => p.restoreId === restoreId)));

  if (!detail) {
    return (
      <div className="flex h-[min(700px,calc(100vh-196px-var(--dock-h,0px)))] flex-col gap-4 rounded-lg border border-border-2 bg-bg-1 p-8" aria-busy aria-label={t('restore.history.loading')}>
        <Skeleton className="h-12 w-96" />
        <Skeleton className="h-40 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    );
  }
  const terminal = TERMINAL_RESTORE.has(detail.summary.state) && !live;
  return (
    <section
      aria-label={terminal ? t(`restore.job.${detail.summary.state === 'running' || detail.summary.state === 'queued' ? 'running' : detail.summary.state}`) : t('restore.job.running')}
      className={cx('flex flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float', !terminal && 'min-h-[420px]')}
      data-testid="restore-job"
      data-state={terminal ? detail.summary.state : 'running'}
    >
      <Header detail={detail} terminal={terminal} tones={tones} cancelling={live?.cancelling ?? false} />
      <div className="grid flex-1 auto-rows-min grid-cols-[repeat(auto-fit,minmax(380px,1fr))] gap-4 px-8 pt-2 pb-8">
        {detail.items.map((item, i) => (
          <ItemCard
            key={item.id}
            item={item}
            index={i}
            tones={tones}
            withSafety={detail.safetyBackup.enabled}
            progress={progress.find((p) => p.itemId === item.id)}
            livePhase={live?.items[item.id]?.phase}
            liveState={live?.items[item.id]?.state}
            terminal={terminal}
          />
        ))}
      </div>
    </section>
  );
}

function Header({ detail, terminal, tones, cancelling }: { detail: RestoreDetailDto; terminal: boolean; tones: IdentityTones; cancelling: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const open = useRestoreUi((s) => s.open);
  const openDetail = useRestoreUi((s) => s.openDetail);
  const cancel = useCancelRestore();
  const toast = useToasts((s) => s.push);
  const s = detail.summary;
  const state = terminal ? s.state : 'running';
  const ok = state === 'succeeded';
  const bad = state === 'failed';
  const partial = state === 'partiallySucceeded';
  const serverId = s.servers[0]?.id;
  const undo = terminal && detail.safetyBackup.versionIds.length > 0 && serverId;

  return (
    <header className="flex items-start gap-5 px-8 pt-7 pb-6">
      <span className="relative grid size-14 shrink-0 place-items-center">
        <AnimatePresence mode="wait" initial={false}>
          <motion.span
            key={state}
            initial={{ scale: reduced ? 1 : 0.6, opacity: 0 }}
            animate={{ scale: 1, opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : spring.snappy}
            className="grid size-14 place-items-center rounded-full"
            style={
              state === 'running'
                ? { background: tones.tint, color: tones.vivid, boxShadow: `inset 0 0 0 1.5px ${tones.halo}` }
                : ok
                  ? { background: 'var(--tint-ok)', color: 'var(--line-active)' }
                  : bad
                    ? { background: 'var(--tint-err)', color: 'var(--line-err)' }
                    : partial
                      ? { background: 'var(--tint-warn)', color: 'var(--line-warn)' }
                      : { background: 'var(--tint-off)', color: 'var(--fg-2)' }
            }
          >
            {state === 'running' ? (
              <RotateCcw size={24} className={reduced ? undefined : 'loop-spin-reverse'} aria-hidden />
            ) : ok ? (
              <svg viewBox="0 0 24 24" className="size-7" aria-hidden>
                <motion.path
                  d="M5 12.5l4.5 4.5L19 7.5"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth={2.6}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  initial={{ pathLength: reduced ? 1 : 0 }}
                  animate={{ pathLength: 1 }}
                  transition={reduced ? reducedPreset : celebrate.check}
                />
              </svg>
            ) : bad ? (
              <X size={26} strokeWidth={2.6} aria-hidden />
            ) : partial ? (
              <TriangleAlert size={24} aria-hidden />
            ) : (
              <CircleAlert size={24} aria-hidden />
            )}
          </motion.span>
        </AnimatePresence>
        {ok && !reduced && (
          <motion.span
            aria-hidden
            className="pointer-events-none absolute inset-0 rounded-full border-2 border-ok"
            initial={{ scale: 1, opacity: 0.7 }}
            animate={{ scale: celebrate.waveScale, opacity: 0 }}
            transition={celebrate.wave}
          />
        )}
      </span>
      <div className="min-w-0 flex-1 pt-1">
        <h2 className="text-xl font-semibold tracking-[-0.02em] text-fg-1">{t(`restore.job.${state === 'queued' ? 'running' : state}`)}</h2>
        <p className="mt-1 text-sm text-fg-2">
          {state === 'running'
            ? t('restore.job.runningBody')
            : t('restore.job.resultBody', { title: s.title, duration: s.durationMs !== undefined ? formatDuration(s.durationMs, locale) : '—' })}
        </p>
        {terminal && detail.safetyBackup.versionIds.length > 0 && (
          <p className="mt-2 flex items-center gap-1.5 text-xs text-fg-3">
            <ShieldCheck size={13} className="text-ok" aria-hidden />
            {t('restore.history.safety')}
          </p>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center justify-end gap-2 pt-1">
        {!terminal ? (
          <>
            <Button size="sm" variant="ghost" icon={<Workflow size={13} aria-hidden />} onClick={() => navigate('schematic')}>
              {t('restore.job.showSchematic')}
            </Button>
            <Button
              size="sm"
              variant="danger"
              icon={<X size={13} aria-hidden />}
              disabled={cancelling}
              onClick={() => cancel.mutate(s.id, { onError: (e) => toast({ tone: 'err', text: t('restore.toast.cancelFailed', { message: errorText(t, e) }) }) })}
            >
              {cancelling ? t('restore.job.cancelling') : t('restore.job.cancel')}
            </Button>
          </>
        ) : (
          <>
            <Button size="sm" variant="ghost" icon={<ScrollText size={13} aria-hidden />} onClick={() => openDetail(s.id)}>
              {t('restore.job.log')}
            </Button>
            <Button size="sm" icon={<Plus size={13} aria-hidden />} onClick={() => open({})}>
              {t('restore.job.another')}
            </Button>
            {undo && (
              <Button
                size="sm"
                variant="primary"
                icon={<RotateCcw size={13} aria-hidden />}
                title={t('restore.job.undoHint')}
                onClick={() => open({ serverId, versionIds: detail.safetyBackup.versionIds, undo: true })}
              >
                {t('restore.job.undo')}
              </Button>
            )}
          </>
        )}
      </div>
    </header>
  );
}

function ItemCard({
  item,
  index,
  tones,
  withSafety,
  progress,
  livePhase,
  liveState,
  terminal,
}: {
  item: RestoreItemDto;
  index: number;
  tones: IdentityTones;
  withSafety: boolean;
  progress: RestoreProgressDto | undefined;
  livePhase: RestoreItemDto['phase'];
  liveState: RestoreItemDto['state'] | undefined;
  terminal: boolean;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const db = item.kind === 'database';
  const Icon = db ? Database : Folder;
  const state = terminal ? item.state : (liveState ?? item.state);
  const phase = progress?.phase ?? livePhase ?? item.phase;
  const running = state === 'running';
  const fraction = progress ? restoreFraction(progress) : state === 'succeeded' ? 1 : 0;
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);

  const done = new Set(item.phases.filter((p) => p.outcome === 'completed').map((p) => p.phase));
  const failedPhase = item.phases.find((p) => p.outcome === 'failed')?.phase;

  return (
    <motion.article
      initial={{ opacity: 0, y: reduced ? 0 : 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: index * stagger.nodes * 2 }}
      className={cx(
        'relative flex flex-col gap-4 overflow-hidden rounded-node border bg-bg-2 p-5 shadow-node',
        state === 'failed' ? 'border-err/40' : 'border-border-1',
      )}
      style={running ? { boxShadow: `0 0 0 1px ${tones.halo}, 0 0 30px -10px ${tones.glow}, var(--shadow-node)` } : undefined}
      aria-label={itemTitle(item)}
      data-item-state={state}
    >
      <span aria-hidden className="absolute top-4 bottom-4 left-0 w-[3px] rounded-r-full" style={{ background: state === 'failed' ? 'var(--line-err)' : running ? tones.vivid : state === 'succeeded' ? tones.base : 'var(--line-off)' }} />
      <div className="flex items-center gap-3">
        <span className="grid size-10 shrink-0 place-items-center rounded-full" style={{ background: tones.tint, color: running ? tones.vivid : tones.base }}>
          <Icon size={17} aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className={cx('truncate font-semibold text-fg-1', db ? 'text-md' : 'num text-[13.5px]')}>{itemTitle(item)}</h3>
          <p className="num truncate text-xs text-fg-3">{targetText(t, item.target)}</p>
        </div>
        <Badge tone={ITEM_STATE_TONE[state]} icon={running ? <LoaderCircle size={12} className="loop-spin" aria-hidden /> : state === 'succeeded' ? <Check size={12} aria-hidden /> : undefined}>
          {running && phase ? t(`restore.phase.${phase}`) : t(`restore.itemState.${state}`)}
        </Badge>
      </div>

      {/* Pipeline: every phase, the current one lit in the identity colour. */}
      <ol className="flex items-center gap-1" aria-label={t('restore.job.phases')}>
        {phasesOf(withSafety).map((p) => {
          const current = running && p === phase;
          const isDone = done.has(p) && !current;
          const failed = failedPhase === p;
          return (
            <li key={p} className="min-w-0 flex-1" title={t(`restore.phase.${p}`)}>
              <span
                className={cx('relative block h-1.5 overflow-hidden rounded-full', !isDone && !current && !failed && 'bg-[var(--ring-track)]')}
                style={failed ? { background: 'var(--line-err)' } : isDone ? { background: RESTORE_PHASE_COLOR[p], opacity: 0.75 } : current ? { background: tones.vivid } : undefined}
              >
                {current && !reduced && <span className="restore-stripes" />}
              </span>
              <span className={cx('mt-1.5 block truncate text-[10.5px]', current ? 'font-semibold text-fg-1' : failed ? 'text-err' : isDone ? 'text-fg-2' : 'text-fg-3')}>{t(`restore.phase.${p}`)}</span>
            </li>
          );
        })}
      </ol>

      <AnimatePresence mode="wait" initial={false}>
        {running || state === 'pending' ? (
          <motion.div key="live" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={quick} className="flex flex-col gap-2">
            <div className="flex items-baseline justify-between gap-3 text-xs">
              <span className="num text-[22px] font-semibold tracking-[-0.03em] text-fg-1">{formatPercent(fraction, locale)}</span>
              <span className="num flex items-center gap-3 text-fg-2">
                {progress && progress.throughputBps > 0 && <span>{formatThroughput(progress.throughputBps, locale)}</span>}
                {progress?.etaS !== undefined && <span className="text-fg-3">{t('restore.job.eta', { eta: formatEta(progress.etaS) })}</span>}
                {!progress && phase === 'safetyBackup' && <span className="text-fg-3">{t('restore.job.waitingSafety')}</span>}
              </span>
            </div>
            <span className="h-2 overflow-hidden rounded-full bg-[var(--ring-track)]" role="progressbar" aria-valuenow={Math.round(fraction * 100)} aria-valuemin={0} aria-valuemax={100} aria-label={itemTitle(item)}>
              <motion.span className="block h-full origin-left rounded-full" style={{ scaleX: bar, background: tones.vivid, boxShadow: `0 0 12px ${tones.glow}` }} />
            </span>
            <p className="num h-4 truncate text-[11px] text-fg-3">{progress?.currentItem ?? ''}</p>
          </motion.div>
        ) : (
          <motion.dl key="result" initial={{ opacity: 0, y: reduced ? 0 : 4 }} animate={{ opacity: 1, y: 0 }} transition={reduced ? reducedPreset : smooth} className="grid grid-cols-3 gap-4">
            <Metric label={db ? t('restore.job.rowsLabel') : t('restore.job.filesLabel')} value={formatNumber(item.restoredItems, locale)} sub={formatBytes(item.restoredBytes, locale)} />
            {item.skipped > 0 ? (
              <Metric label={t('restore.job.skippedLabel')} value={formatNumber(item.skipped, locale)} sub={item.warnings > 0 ? t('restore.job.warnings', { count: item.warnings }) : undefined} />
            ) : (
              <Metric label={item.warnings > 0 ? t('restore.job.warningsLabel') : t('restore.job.noWarnings')} value={formatNumber(item.warnings, locale)} tone={item.warnings > 0 ? 'warn' : undefined} />
            )}
            <Metric label={t('restore.job.duration')} value={item.durationMs !== undefined ? formatDuration(item.durationMs, locale) : '—'} />
          </motion.dl>
        )}
      </AnimatePresence>

      {item.error && (
        <p className="rounded-sm border border-err/30 bg-tint-err px-3 py-2 text-xs leading-relaxed text-fg-1">
          <span className="font-semibold text-err">{t('restore.job.error')}: </span>
          {item.error.message}
        </p>
      )}
    </motion.article>
  );
}

function Metric({ label, value, sub, tone }: { label: string; value: string; sub?: ReactNode; tone?: 'warn' }) {
  return (
    <div className="min-w-0">
      <dd className={cx('num text-[20px] leading-tight font-semibold tracking-[-0.02em]', tone === 'warn' ? 'text-warn' : 'text-fg-1')}>{value}</dd>
      <dt className="truncate text-xs text-fg-3">{label}</dt>
      {sub && <dd className="num truncate text-[11px] text-fg-3">{sub}</dd>}
    </div>
  );
}
