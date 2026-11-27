/**
 * The timeline of the step "Cuándo" (SDD §14.9): one lane per resource (the database on top),
 * a point per version (protected ones with a pin), and a vertical cursor that is dragged — or
 * moved with the keyboard — to pick the instant. In each lane the version that will be used
 * (the last one before the cursor, `PointInTimeResolver`) lights up in the server's identity
 * colour, with a bar that reaches the cursor: "this state lasts until then". What lies after the
 * cursor dims. A click on a point fixes that version in its lane only.
 */
import { Database, Folder, Pin, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { IdentityTones } from '@/design-system/identity';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useElementWidth } from '@/features/tasks/hooks/useElementWidth';
import type { RestoreLaneDto, RestoreVersionPointDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { formatAxisDay, formatAxisHour, formatMoment } from '../../model/format';
import { axisTicks, instants, snap, stepTo, tOf, xOf, type TimeWindow } from '../../model/timeline';

const LANE_H = 64;
const AXIS_H = 30;
const LABEL_W = 176;
const DAY = 86_400_000;

export interface TimelineProps {
  lanes: readonly RestoreLaneDto[];
  window: TimeWindow;
  /** Instant of the cursor (ms). */
  at: number;
  now: number;
  /** planId → picked version. */
  picked: Readonly<Record<string, RestoreVersionPointDto>>;
  pins: Readonly<Record<string, string>>;
  tones: IdentityTones;
  onCursor: (t: number) => void;
  onPin: (planId: string, versionId: string | null) => void;
}

export function Timeline({ lanes, window: w, at, now, picked, pins, tones, onCursor, onPin }: TimelineProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const [trackRef, width] = useElementWidth<HTMLDivElement>(720);
  const [dragging, setDragging] = useState(false);
  const handleRef = useRef<HTMLDivElement>(null);
  const points = useMemo(() => instants(lanes).filter((p) => p >= w.from && p <= w.to), [lanes, w]);
  const ticks = useMemo(() => axisTicks(w), [w]);
  const cursorX = Math.min(width, Math.max(0, xOf(at, w, width)));
  const nowX = xOf(now, w, width);
  const height = AXIS_H + lanes.length * LANE_H;

  const fromPointer = (e: PointerEvent<HTMLDivElement>) => {
    const rect = trackRef.current?.getBoundingClientRect();
    if (!rect) return;
    const raw = tOf(e.clientX - rect.left, w, width);
    onCursor(Math.min(now, snap(raw, points, w, width)));
  };

  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    let next: number | undefined;
    if (e.key === 'ArrowLeft' || e.key === 'ArrowDown') next = stepTo(at, points, -1);
    else if (e.key === 'ArrowRight' || e.key === 'ArrowUp') next = stepTo(at, points, 1) ?? now;
    else if (e.key === 'PageDown') next = at - DAY;
    else if (e.key === 'PageUp') next = Math.min(now, at + DAY);
    else if (e.key === 'Home') next = points[0];
    else if (e.key === 'End') next = now;
    else return;
    e.preventDefault();
    if (next !== undefined) onCursor(Math.max(w.from, Math.min(now, next)));
  };

  return (
    <div className="restore-grid relative overflow-hidden rounded-lg border border-border-1 bg-bg-0/50">
      <div className="flex" style={{ height }}>
        {/* Lane labels */}
        <div className="relative z-10 shrink-0 border-r border-border-1 bg-bg-1/70" style={{ width: LABEL_W }}>
          <div style={{ height: AXIS_H }} className="border-b border-border-1" />
          {lanes.map((lane) => (
            <LaneLabel key={lane.planId} lane={lane} tones={tones} pinned={pins[lane.planId] !== undefined} onFollow={() => onPin(lane.planId, null)} />
          ))}
        </div>

        {/* Track */}
        <div
          ref={trackRef}
          className={cx('relative min-w-0 flex-1 touch-none select-none', dragging ? 'cursor-grabbing' : 'cursor-crosshair')}
          onPointerDown={(e) => {
            if (e.button !== 0) return;
            // A point pins instead (the target of a pointer event inside the track is always an element).
            if (e.target instanceof Element && e.target.closest('[data-point]')) return;
            e.currentTarget.setPointerCapture(e.pointerId);
            setDragging(true);
            fromPointer(e);
            handleRef.current?.focus({ preventScroll: true });
          }}
          onPointerMove={(e) => dragging && fromPointer(e)}
          onPointerUp={() => setDragging(false)}
          onPointerCancel={() => setDragging(false)}
        >
          {/* Axis */}
          <div className="absolute inset-x-0 top-0 border-b border-border-1" style={{ height: AXIS_H }} aria-hidden>
            {ticks.map((tick) => {
              const x = xOf(tick.t, w, width);
              // The "Ahora" label owns the space around now.
              const hidden = Math.abs(x - nowX) < 48;
              return (
                <span key={tick.t} className="absolute top-0 bottom-0" style={{ left: x }}>
                  <span className="absolute top-0 bottom-0 w-px bg-border-1" />
                  <span className={cx('num absolute top-2 left-1.5 text-[10.5px] whitespace-nowrap', tick.kind === 'day' ? 'text-fg-2' : 'text-fg-3', hidden && 'invisible')}>
                    {tick.kind === 'day' ? formatAxisDay(tick.t, locale) : formatAxisHour(tick.t, locale)}
                  </span>
                </span>
              );
            })}
          </div>
          {/* Day grid through the lanes */}
          {ticks
            .filter((tick) => tick.kind === 'day')
            .map((tick) => (
              <span key={`g-${tick.t}`} aria-hidden className="absolute bottom-0 w-px bg-border-1/60" style={{ left: xOf(tick.t, w, width), top: AXIS_H }} />
            ))}

          {/* Now */}
          {nowX <= width && (
            <span aria-hidden className="absolute bottom-0 border-l border-dashed border-fg-3/60" style={{ left: nowX, top: AXIS_H - 6 }}>
              <span className="absolute -top-[18px] -translate-x-1/2 text-[10.5px] font-medium text-fg-2">{t('restore.wizard.when.now')}</span>
            </span>
          )}

          {/* Lanes */}
          {lanes.map((lane, li) => {
            const pick = picked[lane.planId];
            const pickX = pick ? xOf(Date.parse(pick.createdAt), w, width) : null;
            const top = AXIS_H + li * LANE_H;
            const pinned = pins[lane.planId] !== undefined;
            return (
              <div key={lane.planId} className="absolute inset-x-0 border-b border-border-1/70" style={{ top, height: LANE_H }} data-lane={lane.planId}>
                <span aria-hidden className="absolute inset-x-0 top-1/2 h-px" style={{ background: tones.faint, opacity: 0.55 }} />
                {/* The state of the picked version lasts until the cursor */}
                {pickX !== null && (
                  <motion.span
                    aria-hidden
                    className="absolute top-1/2 h-[3px] -translate-y-1/2 rounded-full"
                    style={{
                      left: Math.max(0, Math.min(pickX, cursorX)),
                      background: `linear-gradient(90deg, ${tones.base}, ${tones.glow})`,
                      ...(pinned ? { backgroundImage: `repeating-linear-gradient(90deg, ${tones.base} 0 6px, transparent 6px 10px)` } : {}),
                    }}
                    initial={false}
                    animate={{ width: Math.max(0, Math.abs(cursorX - Math.max(0, pickX))) }}
                    transition={dragging || reduced ? { duration: 0 } : spring.snappy}
                  />
                )}
                {lane.versions.map((v) => {
                  const ts = Date.parse(v.createdAt);
                  if (ts < w.from || ts > w.to) return null;
                  return (
                    <VersionPoint
                      key={v.id}
                      lane={lane}
                      version={v}
                      x={xOf(ts, w, width)}
                      tones={tones}
                      used={pick?.id === v.id}
                      after={ts > at && pins[lane.planId] !== v.id}
                      pinnedHere={pins[lane.planId] === v.id}
                      reduced={reduced}
                      onPin={() => onPin(lane.planId, pins[lane.planId] === v.id ? null : v.id)}
                    />
                  );
                })}
              </div>
            );
          })}

          {/* Cursor */}
          <motion.div
            className="pointer-events-none absolute top-0 bottom-0 z-20"
            style={{ left: 0 }}
            initial={false}
            animate={{ x: cursorX }}
            transition={dragging || reduced ? { duration: 0 } : spring.snappy}
          >
            <span aria-hidden className="absolute top-[22px] bottom-0 left-0 w-[2px] -translate-x-1/2 rounded-full bg-fg-1 shadow-[0_0_0_3px_var(--bg-0)]" />
            <div
              ref={handleRef}
              role="slider"
              tabIndex={0}
              aria-label={t('restore.wizard.when.cursor')}
              aria-valuemin={Math.round(w.from)}
              aria-valuemax={Math.round(now)}
              aria-valuenow={Math.round(at)}
              aria-valuetext={formatMoment(at, locale, now)}
              aria-describedby="restore-cursor-help"
              onKeyDown={onKey}
              onPointerDown={(e) => {
                e.stopPropagation();
                trackRef.current?.setPointerCapture(e.pointerId);
                setDragging(true);
              }}
              style={{ transform: `translateX(${handleShift(cursorX, width)})` }}
              className={cx(
                'pointer-events-auto absolute top-0.5 left-0 flex h-[22px] cursor-grab items-center gap-1.5 rounded-full border border-fg-1/20 bg-fg-1 px-2.5 text-[11px] font-semibold whitespace-nowrap text-bg-0 shadow-float outline-none',
                'focus-visible:ring-2 focus-visible:ring-info focus-visible:ring-offset-2 focus-visible:ring-offset-bg-0',
              )}
            >
              <span aria-hidden className="flex gap-[2px]">
                <span className="h-2.5 w-px bg-bg-0/50" />
                <span className="h-2.5 w-px bg-bg-0/50" />
              </span>
              <span className="num">{formatMoment(at, locale, now)}</span>
            </div>
          </motion.div>
        </div>
      </div>
      <p id="restore-cursor-help" className="sr-only">
        {t('restore.wizard.when.cursorHelp')}
      </p>
    </div>
  );
}

/** The label of the cursor stays inside the track near its edges. */
function handleShift(x: number, width: number): string {
  if (x < 70) return `calc(-50% + ${70 - x}px)`;
  if (x > width - 70) return `calc(-50% - ${x - (width - 70)}px)`;
  return '-50%';
}

function LaneLabel({ lane, tones, pinned, onFollow }: { lane: RestoreLaneDto; tones: IdentityTones; pinned: boolean; onFollow: () => void }) {
  const { t } = useTranslation();
  const db = lane.kind === 'database';
  const Icon = db ? Database : Folder;
  return (
    <div className="flex items-center gap-2.5 border-b border-border-1/70 px-3.5" style={{ height: LANE_H }}>
      <span className="grid size-8 shrink-0 place-items-center rounded-full" style={{ background: tones.tint, color: tones.base, boxShadow: `inset 0 0 0 1px ${tones.halo}` }}>
        <Icon size={15} aria-hidden />
      </span>
      <span className="flex min-w-0 flex-col">
        <span className={cx('truncate font-semibold text-fg-1', db ? 'text-sm' : 'num text-[12.5px]')} title={lane.title}>
          {lane.title}
        </span>
        {pinned ? (
          <button type="button" onClick={onFollow} className="flex items-center gap-1 text-left text-[11px] font-medium text-info hover:underline">
            <X size={11} aria-hidden />
            {t('restore.wizard.when.follow')}
          </button>
        ) : (
          <span className="text-[11px] text-fg-3">{t(`access.${lane.access}`)}</span>
        )}
      </span>
    </div>
  );
}

function VersionPoint({
  lane,
  version: v,
  x,
  tones,
  used,
  pinnedHere,
  after,
  reduced,
  onPin,
}: {
  lane: RestoreLaneDto;
  version: RestoreVersionPointDto;
  x: number;
  tones: IdentityTones;
  used: boolean;
  pinnedHere: boolean;
  /** After the cursor: not used (dimmed). */
  after: boolean;
  reduced: boolean;
  onPin: () => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const date = formatMoment(v.createdAt, locale);
  const size = formatBytes(v.storedSize, locale);
  const label = t('restore.wizard.when.point', { lane: lane.title, date, size, contents: v.contents });
  return (
    <Tooltip
      side="top"
      delay={120}
      content={
        <span className="flex flex-col gap-0.5 py-0.5">
          <span className="num font-semibold">{date}</span>
          <span className="text-fg-2">{t('restore.wizard.when.size', { stored: size, original: formatBytes(v.originalSize, locale) })}</span>
          <span className="text-fg-2">{v.contents}</span>
          {v.warnings > 0 && <span className="text-warn">{t('restore.wizard.when.warnings', { count: v.warnings })}</span>}
          {!v.restorable ? (
            <span className="text-err">{t('restore.wizard.when.notRestorable', { status: t(`restore.wizard.when.status.${v.status}`) })}</span>
          ) : (
            <span className="text-fg-3">{used ? t('restore.wizard.when.pointUsed') : t('restore.wizard.when.pointPin')}</span>
          )}
        </span>
      }
    >
      <button
        type="button"
        data-point
        disabled={!v.restorable}
        aria-label={label}
        aria-pressed={pinnedHere}
        onClick={onPin}
        className="group absolute top-1/2 grid size-6 -translate-x-1/2 -translate-y-1/2 cursor-pointer place-items-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-info disabled:cursor-not-allowed"
        style={{ left: x, opacity: after ? 0.38 : 1, transition: 'opacity var(--motion-quick) var(--ease-standard)' }}
        data-used={used || undefined}
      >
        {used && (
          <motion.span
            layoutId={`pick-${lane.planId}`}
            aria-hidden
            className="absolute size-[22px] rounded-full"
            style={{ boxShadow: `0 0 0 2px ${tones.vivid}, 0 0 18px 2px ${tones.glow}` }}
            transition={reduced ? reducedPreset : spring.snappy}
          />
        )}
        {v.restorable ? (
          <span
            aria-hidden
            className={cx('block rounded-full transition-transform duration-150 group-hover:scale-125', used ? 'size-3' : 'size-2.5')}
            style={{ background: used ? tones.vivid : tones.base, boxShadow: `0 0 0 2px var(--bg-1)`, opacity: used ? 1 : 0.85 }}
          />
        ) : (
          <span aria-hidden className="grid size-2.5 place-items-center rounded-full border border-fg-3 bg-bg-1 text-fg-3">
            <X size={7} strokeWidth={3} />
          </span>
        )}
        {v.pinned && (
          <span aria-hidden className="absolute -top-3 left-1/2 -translate-x-1/2" style={{ color: used ? tones.vivid : 'var(--fg-2)' }}>
            <Pin size={10} fill="currentColor" strokeWidth={2} />
          </span>
        )}
      </button>
    </Tooltip>
  );
}
