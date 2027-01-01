/**
 * Bottom dock of active runs (SDD §14.2): bar, phase, speed, ETA and cancel.
 * Hovering a run lights its line on the schematic. Shown only with active or
 * imminent runs; it publishes its height as --dock-h for the overlays above it.
 */
import { CalendarClock, LoaderCircle, X } from 'lucide-react';
import { AnimatePresence, motion, useSpring } from 'motion/react';
import { useEffect, useLayoutEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { progressSpring, reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { IconButton, IndeterminateBar } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSchematicUi } from '@/features/schematic/store';
import { nextRunOf } from '@/features/schematic/model/labels';
import type { RunProgressDto, SchematicDto } from '@/lib/contracts';
import { formatEta, formatNextRun, formatPercent, formatThroughput } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useCancelRun, useSchematic } from '@/lib/ipc';
import { errorText } from '@/lib/errors';
import { progressFraction, useLiveStore } from '@/lib/live-store';
import { isPreparing, preparingFolder, preparingFound, preparingLabel, preparingSummary } from '@/lib/preparing';
import { RestoreDockRow } from '@/features/restore/components/RestoreDockRows';
import { useActiveRestores } from '@/features/restore/hooks/useActiveRestores';
import { TransferRow } from '@/features/destinations/components/TransferRow';
import { useOpenTransfers } from '@/lib/ipc-destinations';
import { useToasts } from './toasts';

const MAX_ROWS = 3;
const NEXT_WINDOW_MS = 2 * 60 * 60_000;

export function RunDock() {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(15_000);
  const { reduced } = useMotionPreference();
  const { data } = useSchematic();
  const progress = useLiveStore((s) => s.progressByPlan);
  const ref = useRef<HTMLDivElement>(null);

  const runs = Object.values(progress);
  // Restores (SDD §14.9) come first: a job with a sub-bar per item.
  const restores = useActiveRestores();
  // Transfers between destinations (SDD §6.11.2): running or paused.
  const transfers = useOpenTransfers().data ?? [];
  const next = data ? nextRunOf(data, now) : undefined;
  const nextSoon = next?.nextRunAt ? Date.parse(next.nextRunAt) - now < NEXT_WINDOW_MS : false;
  const visible = runs.length > 0 || restores.length > 0 || transfers.length > 0 || nextSoon;

  useLayoutEffect(() => {
    const el = ref.current;
    const root = document.documentElement;
    if (!visible || !el) {
      root.style.setProperty('--dock-h', '0px');
      return;
    }
    const update = () => root.style.setProperty('--dock-h', `${el.getBoundingClientRect().height + 16}px`);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [visible]);

  return (
    <AnimatePresence>
      {visible && data && (
        <motion.div
          ref={ref}
          role="region"
          aria-label={t('dock.label')}
          initial={reduced ? { opacity: 0 } : { opacity: 0, y: 24 }}
          animate={{ opacity: 1, y: 0 }}
          exit={reduced ? { opacity: 0 } : { opacity: 0, y: 24 }}
          transition={reduced ? reducedPreset : spring.soft}
          // Above the terminal panel when it is open (`--term-h`, SDD §14.11).
          style={{ bottom: 'calc(var(--term-h, 0px) + 16px)' }}
          className="glass fixed left-1/2 z-40 flex w-[min(980px,calc(100vw-48px))] -translate-x-1/2 items-stretch rounded-lg border border-border-2 shadow-float"
        >
          <ul className="flex min-w-0 flex-1 flex-col py-1.5">
            <AnimatePresence initial={false} mode="popLayout">
              {restores.map((job) => (
                <motion.li
                  key={job.restoreId}
                  layout={reduced ? false : 'position'}
                  initial={{ opacity: 0, y: reduced ? 0 : 8 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={reduced ? reducedPreset : smooth}
                >
                  <RestoreDockRow job={job} />
                </motion.li>
              ))}
            </AnimatePresence>
            <AnimatePresence initial={false} mode="popLayout">
              {transfers.map((tr) => (
                <motion.li
                  key={tr.id}
                  layout={reduced ? false : 'position'}
                  initial={{ opacity: 0, y: reduced ? 0 : 8 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={reduced ? reducedPreset : smooth}
                >
                  <TransferRow transfer={tr} compact />
                </motion.li>
              ))}
            </AnimatePresence>
            <AnimatePresence initial={false} mode="popLayout">
              {runs.slice(0, MAX_ROWS).map((p) => (
                <motion.li
                  key={p.runId}
                  layout={reduced ? false : 'position'}
                  initial={{ opacity: 0, y: reduced ? 0 : 8 }}
                  animate={{ opacity: 1, y: 0 }}
                  exit={{ opacity: 0 }}
                  transition={reduced ? reducedPreset : smooth}
                >
                  <RunRow progress={p} dto={data} />
                </motion.li>
              ))}
            </AnimatePresence>
            {runs.length > MAX_ROWS && (
              <li className="px-4 pb-1 text-xs text-fg-3">{t('dock.more', { count: runs.length - MAX_ROWS })}</li>
            )}
            {runs.length === 0 && restores.length === 0 && transfers.length === 0 && next && (
              <li className="flex h-11 items-center gap-2 px-4 text-sm">
                <CalendarClock size={15} className="text-fg-3" aria-hidden />
                <span className="text-fg-3">{t('dock.next')}</span>
                <span className={cx('text-fg-1', next.kind === 'files' && 'num')}>{next.title}</span>
                <span className="text-fg-3">{formatNextRun(next.nextRunAt ?? '', now, locale)}</span>
              </li>
            )}
          </ul>
          {next && runs.length + restores.length + transfers.length > 0 && (
            <div className="flex w-56 shrink-0 flex-col justify-center gap-0.5 border-l border-border-1 px-4 text-xs">
              <span className="flex items-center gap-1.5 text-fg-3">
                <CalendarClock size={13} aria-hidden />
                {t('dock.next')}
              </span>
              <span className="truncate text-fg-1">
                <span className={next.kind === 'files' ? 'num' : undefined}>{next.title}</span>
                <span className="text-fg-3"> · {formatNextRun(next.nextRunAt ?? '', now, locale)}</span>
              </span>
            </div>
          )}
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function RunRow({ progress: p, dto }: { progress: RunProgressDto; dto: SchematicDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const cancel = useCancelRun();
  const toast = useToasts((s) => s.push);
  const cancelling = useLiveStore((s) => s.cancelling[p.planId] === true);
  const setHover = useSchematicUi((s) => s.setHover);
  const resource = dto.resources.find((r) => r.id === p.planId);
  const server = dto.servers.find((s) => s.id === p.serverId);
  const fraction = progressFraction(p);
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);
  const title = resource?.title ?? p.planId;
  const preparing = isPreparing(p);
  const folder = preparing ? preparingFolder(p, 64) : undefined;
  const summary = preparing ? preparingSummary(t, p, locale) : undefined;
  // The column is narrow: what the walk found says more than the step (the tooltip has both).
  const short = preparing ? (preparingFound(t, p, locale) ?? preparingLabel(t, p)) : undefined;

  return (
    <div
      className="grid h-11 grid-cols-[minmax(230px,1.5fr)_minmax(120px,1.6fr)_48px_minmax(96px,auto)_72px_52px_32px] items-center gap-4 rounded-md px-4 transition-colors hover:bg-hover"
      onMouseEnter={() => setHover({ kind: 'plan', planId: p.planId, serverId: p.serverId })}
      onMouseLeave={() => setHover(null)}
    >
      <span className="flex min-w-0 items-center gap-2 text-sm">
        <LoaderCircle size={14} className={cx('shrink-0 text-ok', !cancelling && 'loop-spin')} aria-hidden />
        <span className={cx('truncate font-medium text-fg-1', resource?.kind === 'files' && 'num text-sm')}>{title}</span>
        <span className="truncate text-fg-3">{server?.name}</span>
        {p.retryAttempt && <span className="shrink-0 text-xs text-fg-2">{t('panel.retryAttempt', { attempt: p.retryAttempt })}</span>}
      </span>
      {preparing ? (
        <IndeterminateBar label={`${title}: ${summary ?? ''}`} />
      ) : (
        <span className="h-1.5 overflow-hidden rounded-full bg-hover" role="progressbar" aria-valuenow={Math.round(fraction * 100)} aria-valuemin={0} aria-valuemax={100} aria-label={title}>
          <motion.span className="block h-full origin-left rounded-full transfer-fill" style={{ scaleX: bar }} />
        </span>
      )}
      <span className="num text-right text-sm font-medium text-fg-1">{preparing ? '' : formatPercent(fraction, locale)}</span>
      <span className="truncate text-xs text-fg-2" title={summary && folder ? `${summary}\n${folder}` : summary} data-testid={preparing ? 'dock-preparing' : undefined}>
        {cancelling ? t('dock.cancelling') : preparing ? short : t(`phase.${p.phase}`)}
      </span>
      <span className="num text-right text-xs text-fg-2">{preparing || p.throughputBps <= 0 ? '' : formatThroughput(p.throughputBps, locale)}</span>
      <span className="num text-right text-xs text-fg-3" title={p.etaS !== undefined ? t('dock.eta', { eta: formatEta(p.etaS) }) : undefined}>
        {p.etaS !== undefined ? formatEta(p.etaS) : ''}
      </span>
      <IconButton
        size="sm"
        label={t('dock.cancel', { title })}
        icon={<X size={14} />}
        disabled={cancelling}
        onClick={() =>
          cancel.mutate(p.runId, { onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }) })
        }
      />
    </div>
  );
}
