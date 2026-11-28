/**
 * Registro (SDD §8, §14.4): the 12-week heatmap on top, then two tabs —
 * Copias (every version, ghosts included) and Actividad (the journal) — with
 * shared chip filters and search. A run opens its detail (Gantt + log).
 */
import { Download, FileBarChart, History, ListTree } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useMemo, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Button, CountUp, Tabs, Tooltip } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useRunOutcomes, useSchematic } from '@/lib/ipc';
import { ActivityList } from './components/ActivityList';
import { FilterBar } from './components/FilterBar';
import { Heatmap } from './components/Heatmap';
import { VersionsList } from './components/VersionsList';
import { ReportView } from '@/features/daily/components/ReportView';
import { VersionIndexHost } from './components/index/VersionIndexHost';
import { addDays, startOfDay } from './model/days';
import { rangeOf, toOutcomeFilter } from './model/filters';
import { UNGROUPED } from '@/lib/contracts';
import { heatmapStart } from './model/heatmap';
import { useCatalogUi, type CatalogTab } from './store';

const TAB_ID = 'registro';

export default function CatalogScreen() {
  const { t } = useTranslation();
  const { t: tDaily } = useTranslation('daily');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const now = useNow(60_000);
  const tab = useCatalogUi((s) => s.tab);
  const setTab = useCatalogUi((s) => s.setTab);
  const filters = useCatalogUi((s) => s.filters);
  const setFilters = useCatalogUi((s) => s.setFilters);
  const schematic = useSchematic();

  const from = heatmapStart(now);
  const heatFilter = useMemo(() => {
    const groupServers = (schematic.data?.servers ?? []).filter((s) => filters.groupIds.includes(s.groupId ?? UNGROUPED)).map((s) => s.id);
    return toOutcomeFilter(filters, from, groupServers);
  }, [filters, from, schematic.data]);
  const heat = useRunOutcomes(heatFilter);
  const all = useRunOutcomes(useMemo(() => ({ from: new Date(from).toISOString() }), [from]));
  const weekStart = addDays(startOfDay(now), -6);
  const failures7 = (all.data ?? []).filter((o) => o.outcome === 'failed' && Date.parse(o.endedAt) >= weekStart).length;
  const selectedDay = filters.range?.kind === 'day' ? startOfDay(Date.parse(filters.range.from)) : null;
  const local = schematic.data?.localNode;

  return (
    <div className="flex h-full flex-col" style={{ paddingBottom: 'var(--dock-h, 0px)' }}>
      <div className="mx-auto w-full max-w-[1320px] shrink-0 px-8 pt-6">
        <div className="flex items-end gap-8 border-b border-border-1">
          <div className="flex min-w-0 flex-1 flex-col justify-between self-stretch">
            <div>
              <h1 className="text-[28px] leading-none font-semibold tracking-[-0.03em] text-fg-1">{t('catalog.title')}</h1>
              <dl className="mt-5 flex flex-wrap items-end gap-x-8 gap-y-2">
                <Stat
                  value={local ? <CountUp value={local.versionCount} format={(n) => formatNumber(n, locale)} /> : '—'}
                  label={t('catalog.summary.kept', { count: local?.versionCount ?? 0 })}
                />
                <Stat value={local ? formatBytes(local.usedByArkaBytes, locale) : '—'} label={t('catalog.summary.space')} />
                <Stat
                  tone={failures7 > 0 ? 'err' : undefined}
                  value={<CountUp value={failures7} format={(n) => formatNumber(n, locale)} />}
                  label={t('catalog.summary.failures', { count: failures7 })}
                />
              </dl>
            </div>
            <div className="mt-6 flex items-end justify-between gap-4">
              <Tabs<CatalogTab>
                value={tab}
                onChange={setTab}
                label={t('catalog.tabs.label')}
                idPrefix={TAB_ID}
                className="-mb-px -ml-3"
                items={[
                  { value: 'versions', label: t('catalog.tabs.versions'), icon: <History size={15} aria-hidden /> },
                  { value: 'activity', label: t('catalog.tabs.activity'), icon: <ListTree size={15} aria-hidden /> },
                  { value: 'report', label: tDaily('report.tab'), icon: <FileBarChart size={15} aria-hidden /> },
                ]}
              />
              <Tooltip content={t('common.phase2')}>
                <span tabIndex={0} className="mb-2 inline-flex rounded-sm">
                  <Button size="sm" icon={<Download size={13} aria-hidden />} disabled>
                    {t('catalog.export')}
                  </Button>
                </span>
              </Tooltip>
            </div>
          </div>
          <div className="mb-4 shrink-0">
            <Heatmap
              outcomes={heat.data ?? []}
              now={now}
              selected={selectedDay}
              onSelect={(day) => setFilters({ range: day ? rangeOf('day', Date.now(), day.start) : null })}
            />
          </div>
        </div>
        {tab !== 'report' && <FilterBar />}
      </div>
      <div className="mx-auto flex min-h-0 w-full max-w-[1320px] flex-1 flex-col px-4">
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={tab}
            id={`${TAB_ID}-${tab}`}
            role="tabpanel"
            aria-labelledby={`${TAB_ID}-tab-${tab}`}
            className="flex min-h-0 flex-1 flex-col"
            initial={{ opacity: 0, y: reduced ? 0 : 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : smooth}
          >
            {tab === 'versions' ? <VersionsList /> : tab === 'activity' ? <ActivityList /> : <ReportView />}
          </motion.div>
        </AnimatePresence>
      </div>
      <VersionIndexHost />
    </div>
  );
}

function Stat({ value, label, tone }: { value: ReactNode; label: string; tone?: 'err' }) {
  return (
    <div className="flex flex-col-reverse">
      <dt className="mt-1 text-xs text-fg-3">{label}</dt>
      <dd className={cx('num text-xl leading-none font-semibold tracking-[-0.02em]', tone === 'err' ? 'text-err' : 'text-fg-1')}>{value}</dd>
    </div>
  );
}
