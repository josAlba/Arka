/**
 * Tareas → Calendario (SDD §14.16): when each task copies and whether they step on each other.
 * Week (scrolls horizontally) and day views, rows by server or by group, a block per run as
 * wide as its average duration (past ones dimmed with their outcome), overlaps and the pause
 * and verification bands. Dragging a block changes the time of its task: the new cron and its
 * next 5 runs are previewed before saving; complex schedules open the editor.
 *
 * Motion: blocks enter staggered (`stagger`), a dropped block settles with `spring.snappy`;
 * reduced motion → no animation. The time is never shown only by colour: each block has an
 * outcome icon and an `aria-label`.
 */
import { AlertTriangle, CalendarClock, CheckCircle2, ChevronLeft, ChevronRight, CircleDashed, Loader2, PauseCircle, ShieldCheck, Unplug, XCircle } from 'lucide-react';
import { animate, motion, useMotionValue } from 'motion/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Button, Dialog, IconButton, Segmented, Skeleton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { CalendarBlockKind, CalendarDto, RetimePreviewDto } from '@/lib/contracts-daily';
import { errorText } from '@/lib/errors';
import { formatClock, formatDateTime, formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { getBackend, usePlans, useUpdatePlan } from '@/lib/ipc';
import { useCalendar } from '@/lib/ipc-daily';
import { LoadError } from '@/shell/LoadError';
import { useToasts } from '@/shell/toasts';
import { useTasksUi } from '../store';
import { HOUR, NAME_MIN_PX, PX_PER_HOUR, dropTime, placeRow, rangeOf, rowOverlaps, rowsOf, shift, stretches, type CalendarView as View, type PlacedBlock, type Row, type RowsBy } from './model';

const LANE_H = 30;
const LABEL_W = 180;

const OUTCOME_ICON: Record<CalendarBlockKind, typeof CheckCircle2> = {
  scheduled: CalendarClock,
  running: Loader2,
  succeeded: CheckCircle2,
  warning: AlertTriangle,
  failed: XCircle,
  cancelled: CircleDashed,
};

interface Drop {
  block: PlacedBlock;
  to: number;
  preview: RetimePreviewDto | null;
  error?: string;
}

export function CalendarView() {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const [view, setView] = useState<View>('week');
  const [by, setBy] = useState<RowsBy>('server');
  const [anchor, setAnchor] = useState(() => Date.now());
  const range = useMemo(() => rangeOf(view, anchor), [view, anchor]);
  const calendar = useCalendar(new Date(range.from).toISOString(), new Date(range.to).toISOString());
  const [drop, setDrop] = useState<Drop | null>(null);
  const openEdit = useTasksUi((s) => s.openEdit);

  const onDrop = (block: PlacedBlock, dx: number) => {
    const to = dropTime(block.start, dx, view);
    if (to === block.start) return;
    if (block.plan.retime !== 'drag') {
      setDrop({ block, to, preview: { supported: false, next: [], reason: block.plan.retime } });
      return;
    }
    setDrop({ block, to, preview: null });
    getBackend()
      .previewRetime({ planId: block.plan.planId, from: block.block.start, to: new Date(to).toISOString() })
      .then(
        (preview) => setDrop((d) => (d && d.block.id === block.id ? { ...d, preview } : d)),
        (e: unknown) => setDrop((d) => (d && d.block.id === block.id ? { ...d, preview: { supported: false, next: [] }, error: String(e) } : d)),
      );
  };

  return (
    <div className="flex min-h-0 flex-col gap-3" data-testid="calendar" aria-busy={calendar.isPlaceholderData || undefined}>
      <div className="flex flex-wrap items-center gap-3">
        <Segmented<View>
          label={t('calendar.tab')}
          value={view}
          onChange={setView}
          options={[
            { value: 'week', label: t('calendar.week') },
            { value: 'day', label: t('calendar.day') },
          ]}
        />
        <div className="flex items-center gap-1">
          <IconButton label={t('calendar.previous')} onClick={() => setAnchor(shift(view, anchor, -1))} icon={<ChevronLeft size={15} />} />
          <Button size="sm" variant="ghost" onClick={() => setAnchor(Date.now())}>
            {t('calendar.today')}
          </Button>
          <IconButton label={t('calendar.next')} onClick={() => setAnchor(shift(view, anchor, 1))} icon={<ChevronRight size={15} />} />
        </div>
        <span className="text-sm font-medium text-fg-1" data-testid="calendar-range">
          {new Date(range.from).toLocaleDateString(locale, { day: 'numeric', month: 'short' })}
          {view === 'week' && ` – ${new Date(range.to - 1).toLocaleDateString(locale, { day: 'numeric', month: 'short', year: 'numeric' })}`}
        </span>
        <span className="ml-auto flex items-center gap-2 text-xs text-fg-3">
          {t('calendar.rowsBy')}
          <Segmented<RowsBy>
            size="sm"
            label={t('calendar.rowsBy')}
            value={by}
            onChange={setBy}
            options={[
              { value: 'server', label: t('calendar.byServer') },
              { value: 'group', label: t('calendar.byGroup') },
            ]}
          />
        </span>
      </div>
      <Legend />
      {calendar.data ? (
        <Grid calendar={calendar.data} view={view} by={by} days={range.days} onDrop={onDrop} />
      ) : calendar.isError ? (
        <LoadError error={calendar.error} onRetry={() => void calendar.refetch()} />
      ) : (
        <Skeleton className="h-72" />
      )}
      <p className="text-xs text-fg-3">{t('calendar.dragHint')}</p>
      <RetimeDialog
        drop={drop}
        onClose={() => setDrop(null)}
        onEditor={(planId) => {
          setDrop(null);
          openEdit(planId);
        }}
      />
    </div>
  );
}

function Legend() {
  const { t } = useTranslation('daily');
  const item = 'inline-flex items-center gap-1.5';
  return (
    <ul className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-fg-3" aria-label={t('calendar.legend')}>
      <li className={item}>
        <CheckCircle2 size={12} className="text-ok" aria-hidden />
        {t('calendar.states.succeeded')}
      </li>
      <li className={item}>
        <XCircle size={12} className="text-err" aria-hidden />
        {t('calendar.states.failed')}
      </li>
      <li className={item}>
        <CalendarClock size={12} aria-hidden />
        {t('calendar.states.scheduled')}
      </li>
      <li className={item}>
        <span className="h-2.5 w-4 rounded-[2px] bg-[repeating-linear-gradient(45deg,var(--line-warn)_0_2px,transparent_2px_5px)]" aria-hidden />
        {t('calendar.overlapShort.server')}
      </li>
      <li className={item}>
        <ShieldCheck size={12} aria-hidden />
        {t('calendar.bands.verification')}
      </li>
      <li className={item}>
        <PauseCircle size={12} aria-hidden />
        {t('calendar.bands.pause')}
      </li>
    </ul>
  );
}

function Grid({ calendar, view, by, days, onDrop }: { calendar: CalendarDto; view: View; by: RowsBy; days: number[]; onDrop: (b: PlacedBlock, dx: number) => void }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const rows = rowsOf(calendar.plans, by, t('calendar.ungrouped'));
  const px = PX_PER_HOUR[view];
  const from = Date.parse(calendar.from);
  const to = Date.parse(calendar.to);
  const width = ((to - from) / HOUR) * px;
  const now = Date.parse(calendar.now);
  const nowX = now >= from && now < to ? ((now - from) / HOUR) * px : null;
  const bands = stretches(calendar.bands, calendar, view);
  const scroller = useRef<HTMLDivElement>(null);
  // Scroll to "now" (or the morning) when the range changes.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    el.scrollLeft = Math.max(0, (nowX ?? 7 * px) - el.clientWidth / 3);
  }, [calendar.from, nowX, px]);
  if (rows.length === 0) return <p className="py-16 text-center text-sm text-fg-3">{t('calendar.empty')}</p>;
  const hours = view === 'day' ? 1 : 6;
  const ticks: number[] = [];
  for (let h = 0; h < (to - from) / HOUR; h += hours) ticks.push(h);
  let index = 0;
  return (
    <div className="flex min-h-0 overflow-hidden rounded-md border border-border-1 bg-bg-2 shadow-node">
      <div className="shrink-0 border-r border-border-1" style={{ width: LABEL_W }}>
        <div className="h-9 border-b border-border-1" />
        {rows.map((row) => (
          <RowLabel key={row.key} row={row} calendar={calendar} view={view} />
        ))}
      </div>
      <div ref={scroller} className="min-w-0 flex-1 overflow-x-auto">
        <div className="relative" style={{ width }}>
          <div className="sticky top-0 z-10 flex h-9 border-b border-border-1 bg-bg-2">
            {view === 'week'
              ? days.map((d) => (
                  <div key={d} className="shrink-0 border-r border-border-1 pt-1.5 text-xs font-medium text-fg-2" style={{ width: 24 * px }}>
                    {/* Sticky: the day being scrolled through keeps its name in view. */}
                    <span className="sticky left-0 inline-block bg-bg-2 px-2">
                      {new Date(d).toLocaleDateString(locale, { weekday: 'short', day: 'numeric' })}
                    </span>
                  </div>
                ))
              : ticks.map((h) => (
                  <div key={h} className="shrink-0 border-r border-border-1/60 pt-2 pl-1 font-mono text-[10px] text-fg-3" style={{ width: hours * px }}>
                    {String(h).padStart(2, '0')}:00
                  </div>
                ))}
          </div>
          {bands.map((b, i) => (
            <div
              key={`${b.kind}${i}`}
              data-testid={`band-${b.kind}`}
              aria-label={t(`calendar.bands.${b.kind === 'pause' ? 'pause' : 'verification'}`)}
              className={cx('pointer-events-none absolute top-9 bottom-0', b.kind === 'pause' ? 'bg-[color-mix(in_oklch,var(--line-off)_22%,transparent)]' : 'bg-[color-mix(in_oklch,var(--info)_7%,transparent)]')}
              style={{ left: b.left, width: b.width }}
            />
          ))}
          {rows.map((row) => {
            const placed = row.lane ? null : placeRow(row, calendar, view);
            const height = row.lane ? 36 : Math.max(1, placed?.lanes ?? 1) * LANE_H + 8;
            const overlaps = stretches(rowOverlaps(row, calendar.overlaps), calendar, view);
            return (
              <div key={row.key} className="relative border-b border-border-1/70" style={{ height }} data-testid={`calendar-row-${row.key}`}>
                {row.lane && <p className="absolute top-2.5 left-3 text-xs text-fg-3">{t(row.lane === 'onConnect' ? 'calendar.onConnectHint' : 'calendar.manualHint')}</p>}
                {overlaps.map((o, i) => (
                  <div
                    key={i}
                    data-testid={`overlap-${o.kind}`}
                    role="img"
                    aria-label={t(`calendar.overlaps.${o.kind === 'concurrency' ? 'concurrency' : o.kind === 'destination' ? 'destination' : 'server'}`, { server: row.label, limit: o.limit })}
                    title={t(`calendar.overlaps.${o.kind === 'concurrency' ? 'concurrency' : o.kind === 'destination' ? 'destination' : 'server'}`, { server: row.label, limit: o.limit })}
                    className="absolute top-0 bottom-0 border-x border-[var(--line-warn)] bg-[repeating-linear-gradient(45deg,color-mix(in_oklch,var(--line-warn)_30%,transparent)_0_3px,transparent_3px_8px)]"
                    style={{ left: o.left, width: o.width }}
                  >
                    <AlertTriangle size={11} className="absolute top-0.5 left-0.5 text-warn" aria-hidden />
                  </div>
                ))}
                {placed?.blocks.map((b) => (
                  <BlockBox key={b.id} block={b} view={view} index={index++} onDrop={onDrop} />
                ))}
              </div>
            );
          })}
          {nowX !== null && (
            <div className="pointer-events-none absolute top-0 bottom-0 z-20 w-px bg-accent" style={{ left: nowX }} aria-hidden>
              <span className="absolute -top-0 -left-[11px] rounded-sm bg-accent px-1 text-[9px] font-medium text-bg-0">{t('calendar.now')}</span>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function RowLabel({ row, calendar, view }: { row: Row; calendar: CalendarDto; view: View }) {
  const { t } = useTranslation('daily');
  const placed = row.lane ? null : placeRow(row, calendar, view);
  const height = row.lane ? 36 : Math.max(1, placed?.lanes ?? 1) * LANE_H + 8;
  const label = row.lane ? t(`calendar.lanes.${row.lane}`) : row.label;
  const tones = useIdentityTones(row.identity?.hue ?? null);
  return (
    <div className="flex items-center gap-2 border-b border-border-1/70 px-3" style={{ height }}>
      {row.lane ? <Unplug size={13} className="text-fg-3" aria-hidden /> : <span className="size-2.5 shrink-0 rounded-full" style={{ background: row.identity ? tones.base : 'var(--accent)' }} aria-hidden />}
      <span className="min-w-0 truncate text-sm font-medium text-fg-1">{label}</span>
      {row.lane && <span className="ml-auto text-[11px] text-fg-3">{row.plans.map((p) => p.planName).join(', ')}</span>}
    </div>
  );
}

function BlockBox({ block, view, index, onDrop }: { block: PlacedBlock; view: View; index: number; onDrop: (b: PlacedBlock, dx: number) => void }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const x = useMotionValue(0);
  const drag = useRef<{ x0: number; moved: boolean } | null>(null);
  // A drag that moved the block is not a click: it must not open the task.
  const dragged = useRef(false);
  const tones = useIdentityTones(block.plan.identity.hue);
  const draggable = !block.past && block.block.kind === 'scheduled';
  const Icon = OUTCOME_ICON[block.block.kind];
  const named = block.width >= NAME_MIN_PX;
  const label = t('calendar.block', {
    plan: block.plan.planName,
    start: formatClock(block.block.start, locale),
    end: formatClock(block.block.end, locale),
    state: t(`calendar.states.${block.block.kind}`),
  });
  const settle = () => {
    if (reduced) x.set(0);
    else animate(x, 0, spring.snappy);
  };
  const tone =
    block.block.kind === 'failed' ? 'text-err' : block.block.kind === 'warning' ? 'text-warn' : block.block.kind === 'succeeded' ? 'text-ok' : 'text-fg-1';
  return (
    <motion.div
      role="button"
      tabIndex={0}
      aria-label={label}
      title={`${label}${block.plan.estimated ? ` · ${t('calendar.estimated')}` : ` · ${t('calendar.average', { duration: formatDuration(block.plan.averageSecs * 1000, locale) })}`}`}
      data-testid="calendar-block"
      data-plan={block.plan.planId}
      data-kind={block.block.kind}
      initial={reduced ? false : { opacity: 0, scale: 0.96 }}
      animate={{ opacity: block.past ? 0.55 : 1, scale: 1 }}
      transition={reduced ? reducedPreset : { ...spring.snappy, delay: Math.min(index, 40) * stagger.list }}
      className={cx(
        'absolute flex items-center gap-1 overflow-hidden rounded-sm border text-[11px] whitespace-nowrap select-none',
        // Narrow: only the outcome icon, whole and centred; the name is in the tooltip and label.
        named ? 'px-1.5' : 'justify-center px-0',
        draggable ? 'cursor-grab active:cursor-grabbing' : 'cursor-default',
        block.plan.estimated && 'border-dashed',
      )}
      style={{
        x,
        left: block.left,
        width: block.width,
        top: 4 + block.lane * LANE_H,
        height: LANE_H - 6,
        background: block.past ? 'var(--bg-1)' : tones.tint,
        borderColor: tones.base,
        color: 'var(--fg-1)',
      }}
      onPointerDown={(e) => {
        if (!draggable || e.button !== 0) return;
        (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
        drag.current = { x0: e.clientX, moved: false };
      }}
      onPointerMove={(e) => {
        if (!drag.current) return;
        const dx = e.clientX - drag.current.x0;
        if (Math.abs(dx) > 3) drag.current.moved = true;
        x.set(dx);
      }}
      onPointerUp={(e) => {
        const d = drag.current;
        drag.current = null;
        if (!d) return;
        const dx = e.clientX - d.x0;
        settle();
        dragged.current = d.moved;
        if (d.moved) onDrop(block, dx);
      }}
      onClick={() => {
        if (dragged.current) {
          dragged.current = false;
          return;
        }
        // A click opens the detail of the task (SDD §14.4).
        navigate('tasks', block.plan.planId);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          e.preventDefault();
          navigate('tasks', block.plan.planId);
          return;
        }
        if (!draggable) return;
        // Keyboard: ←/→ move the block by 15 minutes.
        const step = (15 / 60) * PX_PER_HOUR[view];
        if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') {
          e.preventDefault();
          onDrop(block, e.key === 'ArrowRight' ? step : -step);
        }
      }}
    >
      <Icon size={11} className={cx('shrink-0', tone, block.block.kind === 'running' && !reduced && 'animate-spin')} aria-hidden />
      {named && (
        <span className="truncate" data-testid="calendar-block-name">
          {block.plan.planName}
        </span>
      )}
    </motion.div>
  );
}

function RetimeDialog({ drop, onClose, onEditor }: { drop: Drop | null; onClose: () => void; onEditor: (planId: string) => void }) {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const plans = usePlans();
  const update = useUpdatePlan();
  const toast = useToasts((s) => s.push);
  const preview = drop?.preview ?? null;
  const save = () => {
    const plan = plans.data?.find((p) => p.id === drop?.block.plan.planId);
    if (!drop || !plan || !preview?.cron) return;
    update.mutate(
      {
        planId: plan.id,
        input: { name: plan.name, schedule: { kind: 'cron', expression: preview.cron }, retention: plan.retention, options: plan.options, enabled: plan.enabled },
      },
      {
        onSuccess: () => {
          toast({ tone: 'ok', text: t('calendar.retime.saved') });
          onClose();
        },
        onError: (e) => toast({ tone: 'err', text: errorText(tt, e) }),
      },
    );
  };
  return (
    <Dialog
      open={drop !== null}
      onOpenChange={(open) => !open && onClose()}
      title={t('calendar.retime.title', { name: drop?.block.plan.planName ?? '' })}
      icon={<CalendarClock size={18} aria-hidden />}
      size="sm"
      footer={
        preview?.supported ? (
          <>
            <Button variant="ghost" onClick={onClose}>
              {tt('common.cancel')}
            </Button>
            <Button variant="primary" onClick={save} disabled={update.isPending}>
              {t('calendar.retime.save')}
            </Button>
          </>
        ) : preview ? (
          <>
            <Button variant="ghost" onClick={onClose}>
              {tt('common.cancel')}
            </Button>
            <Button variant="primary" onClick={() => drop && onEditor(drop.block.plan.planId)}>
              {t('calendar.retime.openEditor')}
            </Button>
          </>
        ) : undefined
      }
    >
      {!preview ? (
        <Skeleton className="h-24" />
      ) : preview.supported ? (
        <div className="flex flex-col gap-3" data-testid="retime-preview">
          <div>
            <p className="text-xs text-fg-3">{t('calendar.retime.cron')}</p>
            <p className="mt-0.5 text-sm text-fg-1">
              {preview.scheduleLabel} · <code className="font-mono text-xs text-fg-2">{preview.cron}</code>
            </p>
          </div>
          <div>
            <p className="text-xs text-fg-3">{t('calendar.retime.next')}</p>
            <ol className="mt-1 flex flex-col gap-0.5 font-mono text-xs text-fg-2">
              {preview.next.map((n) => (
                <li key={n}>{formatDateTime(n, locale)}</li>
              ))}
            </ol>
          </div>
        </div>
      ) : (
        <p className="text-sm text-fg-2">{t('calendar.retime.editor')}</p>
      )}
    </Dialog>
  );
}
