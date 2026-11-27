/**
 * Version timeline (SDD §14.3): one dot per version, protected ones with a pin,
 * deleted ones as ghosts. Hover/focus shows size and duration; click protects.
 */
import { Pin, Telescope } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionDto } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatDuration, formatShortDate } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { errorText } from '@/lib/errors';
import { usePinVersion } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { timelinePoints } from '../../model/versions';
import { exploreVersion } from '@/features/data-explorer/entry';

export function VersionTimeline({ versions }: { versions: VersionDto[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const pin = usePinVersion();
  const toast = useToasts((s) => s.push);
  const togglePin = (v: VersionDto) =>
    pin.mutate(
      { versionId: v.id, pinned: !v.pinned },
      { onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }) },
    );
  const { points, from } = timelinePoints(versions, now);
  const latest = points.find((p) => p.latest)?.version ?? versions[0];
  const [focusId, setFocusId] = useState<string | null>(null);
  const focused = versions.find((v) => v.id === focusId) ?? latest;

  if (versions.length === 0) return <p className="text-sm text-fg-3">{t('panel.noVersions')}</p>;

  return (
    <div className="flex flex-col gap-3">
      <div className="relative h-14 px-2" onMouseLeave={() => setFocusId(null)}>
        <div className="absolute top-8 right-2 left-2 h-px bg-border-2" aria-hidden />
        <div className="relative h-full">
          {points.map((p, i) => {
            const v = p.version;
            const deleted = v.status === 'deleted';
            const active = focused?.id === v.id;
            const label = `${formatDateTime(v.createdAt, locale)} · ${t(`panel.version.${v.status}`)}${v.pinned ? ` · ${t('panel.version.pinned')}` : ''}`;
            return (
              <motion.button
                key={v.id}
                type="button"
                aria-label={label}
                aria-pressed={v.pinned}
                disabled={deleted}
                onMouseEnter={() => setFocusId(v.id)}
                onFocus={() => setFocusId(v.id)}
                onClick={() => togglePin(v)}
                initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.3 }}
                animate={{ opacity: deleted ? 0.5 : 1, scale: 1 }}
                transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.2 + Math.min(i, stagger.listMax) * stagger.list }}
                className="absolute top-8 grid size-5 -translate-x-1/2 -translate-y-1/2 place-items-center rounded-full disabled:cursor-default"
                style={{ left: `${p.x * 100}%` }}
              >
                <span
                  aria-hidden
                  className={cx('block rounded-full transition-transform duration-150', active && 'scale-125')}
                  style={
                    deleted
                      ? { width: 7, height: 7, boxShadow: 'inset 0 0 0 1.2px var(--fg-3)' }
                      : p.latest
                        ? { width: 10, height: 10, background: 'var(--accent)', boxShadow: '0 0 0 3px var(--tint-ok)' }
                        : { width: 8, height: 8, background: v.pinned ? 'var(--accent)' : 'var(--fg-2)' }
                  }
                />
                {v.pinned && (
                  <Pin size={11} aria-hidden className="absolute -top-3.5 rotate-12 text-ok" fill="currentColor" />
                )}
              </motion.button>
            );
          })}
        </div>
        <div className="num absolute right-2 bottom-0 left-2 flex justify-between text-[10px] text-fg-3" aria-hidden>
          <span>{formatShortDate(new Date(from).toISOString(), locale)}</span>
          <span>{formatShortDate(new Date(now).toISOString(), locale)}</span>
        </div>
      </div>

      <AnimatePresence mode="wait" initial={false}>
        {focused && (
          <motion.div
            key={focused.id}
            initial={{ opacity: 0, y: reduced ? 0 : 3 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="rounded-md border border-border-1 bg-bg-2 px-3 py-2.5"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="num truncate text-xs text-fg-1">{focused.file}</span>
              <span
                className={cx(
                  'shrink-0 text-[11px] font-medium',
                  focused.status === 'deleted' ? 'text-fg-3' : focused.pinned ? 'text-ok' : 'text-fg-2',
                )}
              >
                {focused.pinned ? t('panel.version.pinned') : t(`panel.version.${focused.status}`)}
              </span>
            </div>
            <div className="num mt-1 flex flex-wrap gap-x-3 gap-y-0.5 text-[11px] text-fg-3">
              <span>
                {t('panel.version.sizes', {
                  original: formatBytes(focused.originalSize, locale),
                  stored: formatBytes(focused.storedSize, locale),
                })}
              </span>
              <span>{t('panel.version.duration', { duration: formatDuration(focused.durationMs, locale) })}</span>
              <span className="font-sans">{t(`panel.version.trigger.${focused.trigger}`)}</span>
            </div>
            {focused.status === 'deleted' && focused.deletedReason && (
              <p className="mt-1 text-[11px] text-fg-3">{focused.deletedReason}</p>
            )}
            {focused.status === 'available' && (
              <button
                type="button"
                onClick={() => togglePin(focused)}
                className="mt-2 inline-flex items-center gap-1 text-[11px] font-medium text-info hover:underline"
              >
                <Pin size={11} aria-hidden />
                {focused.pinned ? t('panel.version.unpin') : t('panel.version.pin')}
              </button>
            )}
            {focused.kind === 'database' && focused.status === 'available' && (
              <button
                type="button"
                onClick={() => exploreVersion(focused.id)}
                className="mt-2 ml-3 inline-flex items-center gap-1 text-[11px] font-medium text-info hover:underline"
              >
                <Telescope size={11} aria-hidden />
                {t('explorer.entry.open')}
              </button>
            )}
          </motion.div>
        )}
      </AnimatePresence>
      <p className="text-[11px] text-fg-3">{t('panel.versionsHint')}</p>
    </div>
  );
}
