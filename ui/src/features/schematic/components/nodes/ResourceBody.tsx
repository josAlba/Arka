/**
 * Content of a resource (SDD §14.3 "Contenido de los nodos"): engine and
 * version, size and tables/files, last and next copy, versions bar and space on
 * the Mac. While copying, a progress ring surrounds the icon with the phase.
 */
import { DeferredBadge } from '@/features/daily/components/DeferredBadge';
import { useDeferred } from '@/features/daily/useDeferred';
import { Check, Database, Folder, HardDrive, Layers, PlugZap, TriangleAlert, Usb, X, Zap } from 'lucide-react';
import { AnimatePresence, motion, useSpring } from 'motion/react';
import { useEffect, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { celebrate, progressSpring, quick, reduced as reducedPreset } from '@/design-system/motion';
import { ProgressRing } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ResourceNodeDto, RunProgressDto } from '@/lib/contracts';
import { formatBytes, formatNextRun, formatPercent, formatRelative, formatThroughput } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { progressFraction, useRunProgress } from '@/lib/live-store';
import { isPreparing, preparingLabel } from '@/lib/preparing';
import { useCelebration } from '../../hooks/useRunSignals';
import { engineLabel } from '../../model/labels';
import { StateIcon } from '../StateIcon';
import { IncrementalBadge } from '@/features/incremental/components/IncrementalBadge';

export function ResourceBody({ resource: r, className }: { resource: ResourceNodeDto; className?: string }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const progress = useRunProgress(r.lineState === 'copying' ? r.id : undefined);
  const celebrating = useCelebration([r.id]) !== null;
  const items =
    r.itemCount === undefined
      ? null
      : r.kind === 'database'
        ? t('schematic.resource.tables', { count: r.itemCount })
        : t('schematic.resource.files', { count: r.itemCount });
  const facts = [r.sizeBytes !== undefined ? formatBytes(r.sizeBytes, locale) : null, items].filter(Boolean).join(' · ');

  return (
    <div className={cx('flex h-full flex-col justify-center gap-2 px-4', className)}>
      <div className="flex items-center gap-3">
        <ResourceGlyph resource={r} progress={progress} celebrating={celebrating} />
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline justify-between gap-2">
            <h3
              className={cx(
                'truncate font-semibold tracking-[-0.01em] text-fg-1',
                r.kind === 'files' ? 'num text-md' : 'text-lg',
              )}
              title={r.title}
            >
              {r.title}
            </h3>
            <span className="flex shrink-0 items-center gap-1.5">
              {r.format === 'dedup' && <IncrementalBadge iconOnly testId={`incremental-badge-${r.id}`} />}
              <span className="text-xs text-fg-3">{engineLabel(r, t(`access.${r.access}`))}</span>
            </span>
          </div>
          <p className="tnum mt-0.5 truncate text-xs text-fg-3">{facts}</p>
        </div>
      </div>
      <StatusLine resource={r} progress={progress} />
      {progress && !isPreparing(progress) && (
        <div aria-hidden className="h-1 overflow-hidden rounded-full bg-hover">
          <ProgressBar fraction={progressFraction(progress)} />
        </div>
      )}
    </div>
  );
}

/** Interpolated between samples, never the raw value (SDD §14.6). */
function ProgressBar({ fraction }: { fraction: number }) {
  const { reduced } = useMotionPreference();
  const spring = useSpring(fraction, progressSpring);
  useEffect(() => spring.set(fraction), [spring, fraction]);
  return <motion.div className="transfer-fill h-full origin-left rounded-full" style={{ scaleX: reduced ? fraction : spring }} />;
}

function ResourceGlyph({
  resource: r,
  progress,
  celebrating,
}: {
  resource: ResourceNodeDto;
  progress: RunProgressDto | undefined;
  celebrating: boolean;
}) {
  const { reduced } = useMotionPreference();
  const { t } = useTranslation();
  const locale = useLocale();
  // A source on a removable volume (SDD §6.3.1) shows the drive.
  // MongoDB, Redis and Docker volumes (RF-56…58) have glyphs of their own.
  const Icon =
    r.access === 'mongo'
      ? Layers
      : r.access === 'redis'
        ? Zap
        : r.kind === 'database'
          ? Database
          : r.access === 'docker'
            ? HardDrive
            : r.sourceVolume
              ? Usb
              : Folder;
  const mode = progress ? 'copying' : celebrating ? 'done' : 'idle';
  const value = progress ? progressFraction(progress) : celebrating ? 1 : 0;
  // The identity colour of the server (the `--id-*` of the card); grey only when disabled.
  const disabled = r.lineState === 'disabled';
  const tint = disabled ? 'var(--surface-hover)' : 'var(--id-tint, var(--surface-hover))';
  const ink = disabled ? 'var(--fg-3)' : mode === 'copying' ? 'var(--id-vivid, var(--line-active))' : 'var(--id-base, var(--fg-2))';
  const badge = r.lineState === 'error' ? 'err' : r.lineState === 'warning' ? 'warn' : null;

  return (
    <ProgressRing
      value={value}
      size={40}
      stroke={2.5}
      color="var(--id-vivid, var(--line-active))"
      trackColor={mode === 'idle' ? 'transparent' : 'var(--ring-track)'}
      {...(progress
        ? { label: t('schematic.resource.copyingAria', { title: r.title, phase: t(`phase.${progress.phase}`), percent: formatPercent(value, locale) }) }
        : {})}
    >
      <span
        className="relative grid size-[30px] place-items-center rounded-sm"
        style={{ background: tint, boxShadow: disabled ? undefined : 'inset 0 0 0 1.5px var(--id-base, transparent)', transition: 'background-color var(--motion-crossfade) ease-in-out, box-shadow var(--motion-crossfade) ease-in-out' }}
      >
        {badge && (
          <span
            aria-hidden
            className={cx('absolute -right-1 -bottom-1 z-[1] grid size-[14px] place-items-center rounded-full text-bg-0', badge === 'err' ? 'bg-err' : 'bg-warn')}
            style={{ boxShadow: '0 0 0 2px var(--bg-2)' }}
          >
            {badge === 'err' ? <X size={9} strokeWidth={3.4} /> : <TriangleAlert size={8} strokeWidth={3.2} />}
          </span>
        )}
        <AnimatePresence mode="wait" initial={false}>
          {mode === 'done' ? (
            <motion.svg
              key="done"
              width={16}
              height={16}
              viewBox="0 0 24 24"
              fill="none"
              stroke="var(--id-vivid, var(--line-active))"
              strokeWidth={3}
              strokeLinecap="round"
              strokeLinejoin="round"
              role="img"
              aria-label={t('schematic.resource.done')}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : quick}
            >
              <motion.path
                d="M5 12.5l4.5 4.5L19 7.5"
                initial={reduced ? { opacity: 0 } : { pathLength: 0 }}
                animate={reduced ? { opacity: 1 } : { pathLength: 1 }}
                transition={reduced ? reducedPreset : celebrate.check}
              />
            </motion.svg>
          ) : (
            <motion.span
              key="icon"
              initial={{ opacity: 0, scale: 0.7 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.7 }}
              transition={reduced ? reducedPreset : quick}
              className="grid place-items-center"
            >
              <Icon size={15} strokeWidth={2.2} aria-hidden style={{ color: ink }} />
            </motion.span>
          )}
        </AnimatePresence>
      </span>
    </ProgressRing>
  );
}

function StatusLine({ resource: r, progress }: { resource: ResourceNodeDto; progress: RunProgressDto | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const deferred = useDeferred(r.id);

  if (progress) {
    const preparing = isPreparing(progress);
    return (
      <div className="flex h-5 items-center justify-between gap-2 text-sm">
        <span className="flex min-w-0 items-center gap-1.5 font-medium" style={{ color: 'var(--id-vivid, var(--line-active))' }}>
          <StateIcon state="copying" size={13} color="var(--id-vivid, var(--line-active))" />
          <span className="truncate">{preparing ? preparingLabel(t, progress) : t(`phase.${progress.phase}`)}</span>
          {!preparing && <span className="num">{formatPercent(progressFraction(progress), locale)}</span>}
        </span>
        <span className="num shrink-0 text-fg-2">
          {preparing ? (progress.foundBytes !== undefined ? formatBytes(progress.foundBytes, locale) : '') : progress.throughputBps > 0 ? formatThroughput(progress.throughputBps, locale) : ''}
        </span>
      </div>
    );
  }

  if (r.sourceVolume && !r.sourceVolume.mounted && r.enabled) return <AbsentSource resource={r} volume={r.sourceVolume} />;

  const last = r.lastRun;
  const lastText = last
    ? t(
        last.outcome === 'failed'
          ? 'schematic.resource.lastFailed'
          : last.outcome === 'warnings'
            ? 'schematic.resource.lastWarn'
            : 'schematic.resource.lastOk',
        { when: formatRelative(last.at, now, locale) },
      )
    : t('schematic.resource.never');
  const LastIcon = !last ? null : last.outcome === 'failed' ? X : last.outcome === 'warnings' ? TriangleAlert : Check;
  const lastColor = !last ? 'text-fg-3' : last.outcome === 'failed' ? 'text-err' : last.outcome === 'warnings' ? 'text-warn' : 'text-ok';

  let right: ReactNode;
  if (!r.enabled) {
    right = (
      <span className="flex items-center gap-1 text-fg-3">
        <StateIcon state="disabled" size={12} />
        {t('lineState.disabled')}
      </span>
    );
  } else if (r.lineState === 'warning' || r.lineState === 'offline') {
    // A damaged version (RF-22) says so instead of a generic "Aviso".
    const damaged = r.lineState === 'warning' ? (r.damagedVersions ?? 0) : 0;
    right = (
      <span className={cx('flex items-center gap-1', r.lineState === 'warning' ? 'text-warn' : 'text-fg-3')} data-damaged={damaged > 0 || undefined}>
        <StateIcon state={r.lineState} size={12} />
        {damaged > 0 ? t('ops.schematic.damaged', { count: damaged }) : t(`lineState.${r.lineState}`)}
      </span>
    );
  } else if (deferred) {
    right = <DeferredBadge planId={r.id} />;
  } else if (r.nextRunAt) {
    right = (
      <span className={cx('tabular-nums', r.lineState === 'pending' ? 'text-ok' : 'text-fg-3')}>
        {t('schematic.resource.next', { when: formatNextRun(r.nextRunAt, now, locale) })}
      </span>
    );
  } else {
    right = <span className="text-fg-3">{t('schematic.resource.manual')}</span>;
  }

  return (
    <div className="flex h-5 items-center justify-between gap-2 text-sm">
      <span className={cx('flex min-w-0 items-center gap-1.5', lastColor)}>
        {LastIcon && <LastIcon size={13} strokeWidth={2.5} aria-hidden />}
        <span className="truncate">{lastText}</span>
      </span>
      <span className="shrink-0">{right}</span>
    </div>
  );
}

/** The removable volume of the source is not plugged in (SDD §6.3.1): not a failure. */
function AbsentSource({ resource: r, volume }: { resource: ResourceNodeDto; volume: NonNullable<ResourceNodeDto['sourceVolume']> }) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const now = useNow();
  const text = r.lastRun
    ? t('schematic.sourceAbsentSince', { label: volume.label, when: formatRelative(r.lastRun.at, now, locale) })
    : t('schematic.sourceAbsent', { label: volume.label });
  return (
    <div className="flex h-5 items-center justify-between gap-2 text-sm" data-testid="source-absent">
      <span className="flex min-w-0 items-center gap-1.5 text-fg-2" title={text}>
        <PlugZap size={12} aria-hidden className="shrink-0 text-fg-3" />
        <span className="truncate">{text}</span>
      </span>
      {volume.whenConnected && (
        <span
          className="flex shrink-0 items-center gap-1 rounded-full bg-bg-1 px-1.5 py-px text-2xs text-fg-1 ring-1 ring-border-1"
          title={t('schematic.whenConnected')}
          aria-label={t('schematic.whenConnected')}
          data-testid="when-connected-badge"
        >
          <Usb size={11} aria-hidden />
          {t('schematic.whenConnectedShort')}
        </span>
      )}
    </div>
  );
}
