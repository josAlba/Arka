/**
 * Step 2 — "Cuándo": the timeline with one lane per resource and the cursor, then what will be
 * restored from each lane and, if the picked versions are more than 1 h apart, an amber warning
 * with the difference ("La BD es de las 03:15 y los ficheros de las 04:00").
 */
import { Crosshair, Database, Folder, History, Telescope, TriangleAlert } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { IdentityTones } from '@/design-system/identity';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, Segmented, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RestoreLaneDto, RestoreVersionPointDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { Resolution } from '@/lib/restore-resolver';
import { formatGap, formatMoment } from '../../model/format';
import { RANGES, defaultRange, timeWindow, type TimeRange } from '../../model/timeline';
import { StepTitle } from './RestoreStepper';
import { Timeline } from './Timeline';
import { exploreVersion } from '@/features/data-explorer/entry';

export function StepWhen({
  lanes,
  at,
  now,
  pins,
  resolution,
  tones,
  onCursor,
  onPin,
}: {
  /** The chosen lanes only. */
  lanes: readonly RestoreLaneDto[];
  at: number | null;
  now: number;
  pins: Readonly<Record<string, string>>;
  resolution: Resolution<RestoreVersionPointDto>;
  tones: IdentityTones;
  onCursor: (t: number | null) => void;
  onPin: (planId: string, versionId: string | null) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const cursor = at ?? now;
  const [range, setRange] = useState<TimeRange>(() => {
    const r = defaultRange(lanes, now);
    // A preset instant older than the default window opens a window that shows it.
    if (at !== null && at < timeWindow(lanes, now, r).from) return now - at < 30 * 86_400_000 ? '30d' : 'all';
    return r;
  });
  const w = timeWindow(lanes, now, range);
  const picks = lanes.map((l) => [l, resolution.picked[l.planId]] as const);

  return (
    <div>
      <StepTitle
        title={t('restore.wizard.when.title')}
        body={t('restore.wizard.when.body')}
        aside={
          <div className="flex shrink-0 items-center gap-2">
            <Segmented
              size="sm"
              label={t('restore.wizard.when.rangeLabel')}
              value={range}
              onChange={setRange}
              options={RANGES.map((r) => ({ value: r, label: t(`restore.wizard.when.ranges.${r}`) }))}
            />
            <Button size="sm" variant="ghost" icon={<History size={13} aria-hidden />} disabled={at === null} onClick={() => onCursor(null)}>
              {t('restore.wizard.when.latest')}
            </Button>
          </div>
        }
      />
      <Timeline lanes={lanes} window={w} at={cursor} now={now} picked={resolution.picked} pins={pins} tones={tones} onCursor={onCursor} onPin={onPin} />

      <AnimatePresence initial={false}>
        {resolution.warns && resolution.gapSeconds !== undefined && (
          <motion.div
            key="gap"
            role="status"
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="mt-4 flex items-start gap-2.5 rounded-md border border-warn/35 bg-tint-warn px-3.5 py-2.5 text-sm leading-relaxed text-fg-1"
          >
            <TriangleAlert size={16} className="mt-0.5 shrink-0 text-warn" aria-hidden />
            <span>
              {t('restore.wizard.when.gap', {
                gap: formatGap(t, resolution.gapSeconds),
                detail: picks
                  .filter(([, v]) => v)
                  .map(([l, v]) => t('restore.wizard.when.gapPart', { lane: l.title, date: v ? formatMoment(v.createdAt, locale, now) : '' }))
                  .join(' · '),
              })}
              <span className="block text-xs text-fg-2">{t('restore.wizard.when.gapHint')}</span>
            </span>
          </motion.div>
        )}
      </AnimatePresence>

      <h3 className="mt-6 mb-2 text-xs font-medium text-fg-2">{t('restore.wizard.when.chosen')}</h3>
      <ul className="grid grid-cols-[repeat(auto-fill,minmax(260px,1fr))] gap-3">
        {picks.map(([lane, v]) => (
          <PickCard key={lane.planId} lane={lane} version={v} pinned={pins[lane.planId] !== undefined} tones={tones} reduced={reduced} now={now} />
        ))}
      </ul>
    </div>
  );
}

function PickCard({
  lane,
  version: v,
  pinned,
  tones,
  reduced,
  now,
}: {
  lane: RestoreLaneDto;
  version: RestoreVersionPointDto | undefined;
  pinned: boolean;
  tones: IdentityTones;
  reduced: boolean;
  now: number;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const Icon = lane.kind === 'database' ? Database : Folder;
  return (
    <li className={cx('flex items-center gap-3 rounded-md border bg-bg-2 px-3.5 py-3', v ? 'border-border-1' : 'border-warn/40')} data-pick={lane.planId}>
      <span className="grid size-8 shrink-0 place-items-center rounded-full" style={{ background: tones.tint, color: tones.base }}>
        <Icon size={15} aria-hidden />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className={cx('truncate text-sm font-semibold text-fg-1', lane.kind === 'files' && 'num text-[12.5px]')}>{lane.title}</span>
        <AnimatePresence mode="popLayout" initial={false}>
          <motion.span
            key={v?.id ?? 'none'}
            initial={{ opacity: 0, y: reduced ? 0 : 6 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: reduced ? 0 : -6 }}
            transition={reduced ? reducedPreset : spring.snappy}
            className={cx('num truncate text-xs', v ? 'text-fg-2' : 'text-warn')}
          >
            {v ? formatMoment(v.createdAt, locale, now) : t('restore.wizard.when.noneBefore')}
            {v && <span className="block truncate font-sans text-[11px] text-fg-3">{`${formatBytes(v.originalSize, locale)} · ${v.contents}`}</span>}
          </motion.span>
        </AnimatePresence>
      </span>
      {lane.kind === 'database' && v?.restorable && (
        <Tooltip content={t('explorer.entry.openLong')}>
          <button
            type="button"
            aria-label={`${t('explorer.entry.open')} · ${lane.title}`}
            onClick={() => exploreVersion(v.id)}
            className="grid size-7 shrink-0 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-info"
          >
            <Telescope size={14} aria-hidden />
          </button>
        </Tooltip>
      )}
      {pinned && (
        <span className="inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium" style={{ background: tones.tint, color: tones.vivid }}>
          <Crosshair size={10} aria-hidden />
          {t('restore.wizard.when.pinned')}
        </span>
      )}
    </li>
  );
}
