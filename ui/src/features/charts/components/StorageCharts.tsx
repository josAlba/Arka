/**
 * The space of the Mac panel (SDD §14.3: "espacio por servidor (un *sunburst*)"): what each
 * server and task keeps in a destination — *Este Mac* or any other — and how it grows, with
 * the projection to its capacity ("Al ritmo actual, el disco se llena en ~4 meses", §10.9).
 */
import { motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { draw, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Segmented } from '@/design-system/primitives';
import { tonesOf } from '@/design-system/identity';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import type { SchematicDto } from '@/lib/contracts';
import { THIS_MAC_DESTINATION } from '@/lib/contracts-destinations';
import type { StatsRangeDto, StorageGrowthDto } from '@/lib/contracts-stats';
import { formatBytes, formatShortDate } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDestinations } from '@/lib/ipc-destinations';
import { useStorageGrowth } from '@/lib/ipc-stats';
import { fillForecast, growthGeometry } from '../model/growth';
import { RANGES } from '../model/planSeries';
import { areaPath, linePath, linear } from '../model/scale';
import { arcPath, sunburstLayout, type SunburstArc } from '../model/sunburst';
import { ChartFrame, DataTable, LegendItem } from './ChartFrame';

export function StorageCharts({ dto }: { dto: SchematicDto }) {
  const { t } = useTranslation('charts');
  const destinations = useDestinations();
  const [destination, setDestination] = useState<string>(THIS_MAC_DESTINATION);
  const [range, setRange] = useState<StatsRangeDto>('days90');
  const growth = useStorageGrowth(destination === THIS_MAC_DESTINATION ? null : destination, range);
  const options = (destinations.data ?? []).filter((d) => d.id !== THIS_MAC_DESTINATION);
  return (
    <div className="flex flex-col gap-4">
      {options.length > 0 && (
        <label className="flex items-center gap-2 text-xs text-fg-3">
          {t('storage.destination')}
          <select
            className="min-w-0 flex-1 rounded-sm border border-border-1 bg-bg-1 px-2 py-1 text-xs text-fg-1"
            value={destination}
            onChange={(e) => setDestination(e.target.value)}
            data-testid="storage-destination"
          >
            <option value={THIS_MAC_DESTINATION}>{t('storage.thisMac')}</option>
            {options.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {growth.isError ? (
        <p className="text-xs text-err">{t('storage.error')}</p>
      ) : !growth.data ? (
        <div className="h-56" aria-busy />
      ) : (
        <>
          <Sunburst growth={growth.data} dto={dto} />
          <Segmented
            label={t('range.label')}
            size="sm"
            value={range}
            onChange={setRange}
            options={RANGES.map((r) => ({ value: r, label: t(`range.${r}`) }))}
            className="self-start"
          />
          <Growth growth={growth.data} isThisMac={destination === THIS_MAC_DESTINATION} />
        </>
      )}
    </div>
  );
}

const SIZE = 200;
const C = SIZE / 2;

function Sunburst({ growth, dto }: { growth: StorageGrowthDto; dto: SchematicDto }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const { theme } = useTheme();
  const { reduced } = useMotionPreference();
  const [focused, setFocused] = useState<string | null>(null);
  const layout = sunburstLayout(growth.breakdown);
  if (layout.total <= 0) return <p className="text-xs text-fg-3" data-testid="mac-sunburst">{t('storage.empty')}</p>;
  const server = (id: string) => dto.servers.find((s) => s.id === id);
  const serverName = (id: string) => server(id)?.name ?? t('storage.unknownServer');
  const taskName = (id: string | undefined) => dto.resources.find((r) => r.id === id)?.title ?? t('storage.unknownTask');
  const share = (bytes: number) => `${Math.round((bytes / layout.total) * 100)} %`;
  const label = (arc: SunburstArc) =>
    arc.planId
      ? t('storage.sliceTask', { server: serverName(arc.serverId), name: taskName(arc.planId), bytes: formatBytes(arc.bytes, locale), share: share(arc.bytes) })
      : t('storage.slice', { name: serverName(arc.serverId), bytes: formatBytes(arc.bytes, locale), share: share(arc.bytes) });
  const tones = (id: string) => tonesOf(server(id)?.identity, theme);
  const active = [...layout.servers, ...layout.plans].find((a) => a.key === focused);
  const summary = t('storage.aria', {
    count: layout.servers.length,
    total: formatBytes(layout.total, locale),
    list: layout.servers.map((s) => `${serverName(s.serverId)} ${formatBytes(s.bytes, locale)}`).join(', '),
  });
  const ring = (arcs: SunburstArc[], r0: number, r1: number, tone: 'base' | 'muted', offset: number) =>
    arcs.map((arc, i) => (
      <motion.path
        key={arc.key}
        d={arcPath(C, C, r0, r1, arc.start, arc.end, 0.012)}
        fill={tones(arc.serverId)[tone]}
        stroke="var(--bg-2)"
        strokeWidth={1}
        tabIndex={0}
        role="listitem"
        aria-label={label(arc)}
        className="cursor-default outline-none"
        style={{ transformOrigin: `${C}px ${C}px` }}
        onMouseEnter={() => setFocused(arc.key)}
        onMouseLeave={() => setFocused(null)}
        onFocus={() => setFocused(arc.key)}
        onBlur={() => setFocused(null)}
        initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.9 }}
        animate={{ opacity: focused && focused !== arc.key ? 0.55 : 1, scale: 1 }}
        transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i + offset, stagger.listMax) * stagger.list }}
      >
        <title>{label(arc)}</title>
      </motion.path>
    ));
  return (
    <ChartFrame
      testId="mac-sunburst"
      title={t('storage.title')}
      summary={summary}
      chart={
        <div className="flex items-center gap-4">
          <svg viewBox={`0 0 ${SIZE} ${SIZE}`} className="block w-44 shrink-0" role="list" aria-label={summary}>
            {ring(layout.servers, 38, 62, 'base', 0)}
            {ring(layout.plans, 64, 96, 'muted', layout.servers.length)}
            <text x={C} y={C - 4} textAnchor="middle" className="fill-fg-3 text-[10px]">
              {active ? (active.planId ? taskName(active.planId) : serverName(active.serverId)) : t('storage.total')}
            </text>
            <text x={C} y={C + 12} textAnchor="middle" className="num fill-fg-1 text-[13px] font-semibold">
              {formatBytes(active?.bytes ?? layout.total, locale)}
            </text>
          </svg>
          <ul className="flex min-w-0 flex-1 flex-col gap-1.5 text-xs">
            {layout.servers.slice(0, 6).map((s) => (
              <li key={s.key} className="flex items-center gap-2">
                <span className="inline-block size-2.5 shrink-0 rounded-full" style={{ background: tones(s.serverId).base }} aria-hidden />
                <span className="min-w-0 flex-1 truncate text-fg-2">{serverName(s.serverId)}</span>
                <span className="num text-fg-1">{formatBytes(s.bytes, locale)}</span>
              </li>
            ))}
          </ul>
        </div>
      }
      table={
        <DataTable
          head={[t('storage.columns.server'), t('storage.columns.task'), t('storage.columns.bytes'), t('storage.columns.versions')]}
          rows={layout.plans.map((p) => [serverName(p.serverId), taskName(p.planId), formatBytes(p.bytes, locale), String(p.versions)])}
        />
      }
    />
  );
}

const W = 380;
const H = 110;
const PAD = 4;

function Growth({ growth, isThisMac }: { growth: StorageGrowthDto; isThisMac: boolean }) {
  const { t } = useTranslation('charts');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const g = growthGeometry(growth);
  const x = linear(g.t0, g.t1, PAD, W - PAD);
  const y = linear(0, g.yMax, H - PAD, PAD + 10);
  const points = g.samples.map((s) => ({ x: x(s.t), y: y(s.bytes) }));
  const f = fillForecast(growth);
  const target = isThisMac ? t('growth.targetDisk') : t('growth.targetDestination');
  const forecast =
    f.kind === 'days' || f.kind === 'weeks' || f.kind === 'months' || f.kind === 'years'
      ? t(`growth.forecast.${f.kind}`, { count: f.count, target })
      : f.kind === 'rate'
        ? t('growth.forecast.rate', { size: formatBytes(f.bytesPerDay, locale) })
        : t(`growth.forecast.${f.kind}`);
  const first = g.samples[0];
  const last = g.samples[g.samples.length - 1];
  const summary = t('growth.aria', {
    from: formatShortDate(growth.from, locale),
    to: formatShortDate(growth.to, locale),
    first: formatBytes(first?.bytes ?? 0, locale),
    last: formatBytes(last?.bytes ?? 0, locale),
    forecast,
  });
  const space =
    growth.freeBytes !== undefined
      ? growth.totalBytes !== undefined
        ? t('growth.freeOf', { free: formatBytes(growth.freeBytes, locale), total: formatBytes(growth.totalBytes, locale) })
        : t('growth.free', { free: formatBytes(growth.freeBytes, locale) })
      : null;
  return (
    <div className="flex flex-col gap-2" data-testid="storage-growth">
      <ChartFrame
        title={t('growth.title')}
        summary={summary}
        legend={
          <div className="flex flex-wrap gap-3">
            <LegendItem color="var(--accent)" label={t('growth.used')} />
            {g.projection && <LegendItem color="var(--line-warn)" label={t('growth.projection')} dashed />}
            {g.capacity !== undefined && g.projection?.reachesCapacity && <LegendItem color="var(--line-err)" label={t('growth.capacity')} dashed />}
          </div>
        }
        chart={
          <svg viewBox={`0 0 ${W} ${H}`} className="block w-full" aria-hidden>
            <line x1={PAD} x2={W - PAD} y1={H - PAD} y2={H - PAD} stroke="var(--border-1)" />
            <text x={W - PAD} y={PAD + 8} textAnchor="end" className="fill-fg-3 text-[9px]">
              {formatBytes(g.yMax, locale)}
            </text>
            {points.length > 1 && (
              <motion.path
                d={areaPath(points, H - PAD)}
                fill="var(--accent)"
                fillOpacity={0.14}
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                transition={reduced ? reducedPreset : { ...draw, delay: 0.2 }}
              />
            )}
            <motion.path
              d={linePath(points)}
              fill="none"
              stroke="var(--accent)"
              strokeWidth={2}
              strokeLinejoin="round"
              initial={reduced ? { opacity: 0 } : { pathLength: 0 }}
              animate={reduced ? { opacity: 1 } : { pathLength: 1 }}
              transition={reduced ? reducedPreset : draw}
            />
            {g.capacity !== undefined && g.projection?.reachesCapacity && (
              <line x1={PAD} x2={W - PAD} y1={y(g.capacity)} y2={y(g.capacity)} stroke="var(--line-err)" strokeDasharray="2 3" />
            )}
            {g.projection && (
              <motion.path
                d={linePath([
                  { x: x(g.projection.t0), y: y(g.projection.b0) },
                  { x: x(g.projection.t1), y: y(g.projection.b1) },
                ])}
                fill="none"
                stroke="var(--line-warn)"
                strokeWidth={1.5}
                strokeDasharray="4 3"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                transition={reduced ? reducedPreset : { ...draw, delay: draw.duration }}
              />
            )}
          </svg>
        }
        table={
          <DataTable
            head={[t('growth.columns.day'), t('growth.columns.used'), t('growth.columns.versions')]}
            rows={[...g.samples].reverse().map((s) => [formatShortDate(`${s.day}T12:00:00Z`, locale), formatBytes(s.bytes, locale), String(s.versions)])}
          />
        }
      />
      <p className="text-xs text-fg-2" data-testid="storage-forecast">
        {forecast}
        {space && <span className="text-fg-3"> · {space}</span>}
      </p>
    </div>
  );
}
