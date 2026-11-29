/**
 * The Bases de datos tab (SDD §14.2, §14.4): one table of every database of every server, in the
 * table language of Tareas and Git. `ListDatabases` says which accesses exist and which tasks cover
 * which database; each access lists its databases live (`BrowseSource`, at most three at once),
 * with a skeleton while it loads and the error inline. A row opens the database detail.
 */
import { ArrowDown, ArrowUp, ChevronsUpDown, Database, ListPlus, Search } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Badge, Button, Menu, Skeleton, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { StateIcon } from '@/features/schematic/components/StateIcon';
import { GroupFilterChips } from '@/features/servers/components/groups/GroupFilterChips';
import { useTasksUi } from '@/features/tasks/store';
import { UNGROUPED } from '@/lib/contracts';
import { formatBytes, formatNextRun, formatNumber, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { opensDetail } from '@/lib/openRow';
import { LoadError } from '@/shell/LoadError';
import { ServerName } from '@/shell/IdentityMark';
import { Screen } from '@/shell/Screen';
import { EngineIcon } from '../components/engine';
import { ENGINES, useDatabaseLabel } from '../model/engine';
import { createPreset, databaseParam, useDatabaseRows } from '../hooks';
import { NO_DB_FILTERS, filterDbRows, lastCopy, nextCopy, rowName, sortDbRows, type DbFilters, type DbRow, type DbSort, type DbSortKey } from '../model/table';

const GRID = 'grid grid-cols-[minmax(120px,0.8fr)_minmax(130px,0.9fr)_minmax(160px,1.2fr)_96px_72px_minmax(170px,1.2fr)_minmax(110px,0.8fr)_minmax(110px,0.8fr)] items-center gap-x-4';
const COLUMNS: DbSortKey[] = ['engine', 'server', 'database', 'size', 'tables', 'coverage', 'last', 'next'];

export default function DatabasesScreen() {
  const { t } = useTranslation('databases');
  const { list, rows } = useDatabaseRows();
  const [filters, setFilters] = useState<DbFilters>(NO_DB_FILTERS);
  const [sort, setSort] = useState<DbSort>({ key: 'server', desc: false });
  const visible = useMemo(() => sortDbRows(filterDbRows(rows, filters, UNGROUPED), sort), [rows, filters, sort]);
  const real = rows.filter((r) => r.database !== '');
  const uncovered = real.filter((r) => r.plans.length === 0).length;
  const servers = useMemo(() => [...new Map(rows.map((r) => [r.server.id, r.server])).values()], [rows]);

  return (
    <Screen
      title={t('title')}
      summary={
        list.data && (
          <>
            <span className="text-fg-1">{t('summary', { count: real.length })}</span>
            {uncovered > 0 && <span className="text-warn">{t('uncoveredCount', { count: uncovered })}</span>}
          </>
        )
      }
      toolbar={<Toolbar filters={filters} onChange={setFilters} servers={servers} />}
    >
      {list.isError && !list.data ? (
        <LoadError error={list.error} onRetry={() => void list.refetch()} />
      ) : !list.data ? (
        <div className="flex flex-col gap-2">
          {Array.from({ length: 4 }, (_, i) => (
            <Skeleton key={i} className="h-[60px]" />
          ))}
        </div>
      ) : rows.length === 0 ? (
        <div className="mx-auto flex max-w-md flex-col items-center py-24 text-center" data-testid="databases-empty">
          <span className="grid size-12 place-items-center rounded-lg border border-dashed border-border-2 text-fg-3">
            <Database size={20} aria-hidden />
          </span>
          <h2 className="mt-5 text-xl font-semibold tracking-[-0.02em]">{t('empty.title')}</h2>
          <p className="mt-2 text-sm leading-relaxed text-fg-2">{t('empty.body')}</p>
          <Button variant="primary" className="mt-6" onClick={() => navigate('servers')}>
            {t('empty.action')}
          </Button>
        </div>
      ) : visible.length === 0 ? (
        <p className="py-16 text-center text-sm text-fg-3">{t('filtered')}</p>
      ) : (
        <div role="table" aria-label={t('table')} className="rounded-lg border border-border-1 bg-bg-1/60" data-testid="databases-table">
          <div role="row" className={cx(GRID, 'h-10 border-b border-border-1 px-5 text-xs text-fg-3')}>
            {COLUMNS.map((c) => {
              const active = sort.key === c;
              const Icon = !active ? ChevronsUpDown : sort.desc ? ArrowDown : ArrowUp;
              return (
                <span key={c} role="columnheader" aria-sort={active ? (sort.desc ? 'descending' : 'ascending') : 'none'}>
                  <button
                    type="button"
                    onClick={() => setSort((s) => ({ key: c, desc: s.key === c ? !s.desc : false }))}
                    aria-label={t('sortBy', { column: t(`columns.${c}`) })}
                    className={cx('inline-flex items-center gap-1 rounded-sm hover:text-fg-1 focus-visible:outline-2 focus-visible:outline-accent', active && 'text-fg-1')}
                  >
                    {t(`columns.${c}`)}
                    <Icon size={11} aria-hidden className={active ? 'opacity-100' : 'opacity-40'} />
                  </button>
                </span>
              );
            })}
          </div>
          <div role="rowgroup">
            {visible.map((row, i) => (
              <DatabaseRow key={row.key} row={row} index={i} />
            ))}
          </div>
        </div>
      )}
    </Screen>
  );
}

function Toolbar({ filters, onChange, servers }: { filters: DbFilters; onChange: (f: DbFilters) => void; servers: { id: string; name: string }[] }) {
  const { t } = useTranslation('databases');
  const set = (patch: Partial<DbFilters>) => onChange({ ...filters, ...patch });
  const server = servers.find((s) => s.id === filters.serverIds[0]);
  const chip = (active: boolean) =>
    cx(
      'flex h-7 shrink-0 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors',
      active ? 'border-info/40 bg-tint-info text-info' : 'border-border-1 text-fg-2 hover:bg-hover hover:text-fg-1',
    );
  return (
    <div className="flex flex-wrap items-center gap-2 pb-4">
      <TextInput
        type="search"
        value={filters.search}
        onChange={(e) => set({ search: e.target.value })}
        placeholder={t('search')}
        aria-label={t('search')}
        leading={<Search size={14} />}
        className="w-72"
      />
      <Menu
        trigger={
          <button type="button" className={chip(server !== undefined)}>
            {t('filters.server')}: {server?.name ?? t('filters.allServers')}
          </button>
        }
        items={[
          { key: 'all', label: t('filters.allServers'), onSelect: () => set({ serverIds: [] }) },
          ...servers.map((s) => ({ key: s.id, label: s.name, onSelect: () => set({ serverIds: [s.id] }) })),
        ]}
      />
      {ENGINES.map((e) => (
        <button
          key={e}
          type="button"
          aria-pressed={filters.engines.includes(e)}
          onClick={() => set({ engines: filters.engines.includes(e) ? filters.engines.filter((x) => x !== e) : [...filters.engines, e] })}
          className={chip(filters.engines.includes(e))}
        >
          {t(`engines.${e}`)}
        </button>
      ))}
      <button type="button" aria-pressed={filters.uncovered} onClick={() => set({ uncovered: !filters.uncovered })} className={chip(filters.uncovered)} data-testid="databases-filter-uncovered">
        {t('filters.uncovered')}
      </button>
      <GroupFilterChips value={filters.groupIds} onChange={(groupIds) => set({ groupIds })} />
    </div>
  );
}

function DatabaseRow({ row, index }: { row: DbRow; index: number }) {
  const { t } = useTranslation('databases');
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const openCreate = useTasksUi((s) => s.openCreate);
  const label = useDatabaseLabel();
  const placeholder = row.database === '';
  const name = label(row.engine, row.database);
  const open = () => !placeholder && navigate('databases', databaseParam(row.server.id, row.access, rowName(row), row.container));
  const last = lastCopy(row);
  const next = nextCopy(row);
  const skeleton = <Skeleton className="h-4 w-16" />;
  return (
    <motion.div
      role="row"
      tabIndex={placeholder ? -1 : 0}
      aria-label={placeholder ? undefined : t('open', { database: name, server: row.server.name })}
      data-testid="database-row"
      data-key={row.key}
      onClick={(e) => opensDetail(e.currentTarget, e.target) && open()}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) {
          e.preventDefault();
          open();
        }
      }}
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className={cx(
        GRID,
        'relative min-h-[60px] border-b border-border-1 px-5 py-2.5 text-sm transition-colors last:border-b-0',
        !placeholder && 'cursor-pointer hover:bg-hover focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent',
      )}
    >
      <span role="cell" className="flex min-w-0 flex-col">
        <span className="flex items-center gap-1.5 text-fg-1" data-engine={row.engine}>
          <span className="text-fg-3">
            <EngineIcon engine={row.engine} container={row.container !== undefined} size={14} />
          </span>
          {t(`engines.${row.engine}`)}
        </span>
        <span className="num truncate text-xs text-fg-3">{row.engineVersion ?? ''}</span>
      </span>
      <span role="cell" className="min-w-0">
        <ServerName name={row.server.name} identity={row.server.identity} size={18} className="inline-flex min-w-0 items-center gap-1.5 text-fg-1" />
      </span>
      <span role="cell" className="flex min-w-0 flex-col">
        {placeholder ? (
          row.live.kind === 'error' ? (
            <span className="line-clamp-2 text-xs text-err" data-testid="database-row-error">
              {t('unreadable', { message: row.live.message })}
            </span>
          ) : (
            <span className="text-xs text-fg-3">{t('listing')}</span>
          )
        ) : (
          <>
            <span className="num truncate font-medium text-fg-1" title={rowName(row)}>
              {name}
            </span>
            {row.container && <span className="truncate text-xs text-fg-3">{t('inContainer', { name: row.container })}</span>}
            {row.path && (
              <span className="num truncate text-xs text-fg-3" title={row.path}>
                {row.path}
              </span>
            )}
            {row.live.kind === 'error' && <span className="line-clamp-1 text-xs text-err">{t('unreadable', { message: row.live.message })}</span>}
          </>
        )}
      </span>
      <span role="cell" className="num text-xs text-fg-2" title={row.path || row.container ? t('lastMeasured') : undefined}>
        {row.live.kind === 'loading' ? skeleton : row.live.kind === 'ok' && row.live.sizeBytes !== undefined ? formatBytes(row.live.sizeBytes, locale) : t('none')}
      </span>
      <span role="cell" className="num text-xs text-fg-2">
        {row.live.kind === 'loading' ? skeleton : row.live.kind === 'ok' && row.live.tableCount !== undefined ? formatNumber(row.live.tableCount, locale) : t('none')}
      </span>
      <span role="cell" className="flex min-w-0 flex-wrap items-center gap-1.5">
        {placeholder ? null : row.plans.length === 0 ? (
          <>
            <Badge tone="warn">{t('noCopy')}</Badge>
            <Button size="sm" variant="ghost" icon={<ListPlus size={13} aria-hidden />} onClick={() => openCreate(row.server.id, createPreset(row))}>
              {t('createTask')}
            </Button>
          </>
        ) : (
          row.plans.map((p) => (
            <span key={p.id} className="inline-flex max-w-full items-center gap-1 truncate text-xs text-fg-1">
              <StateIcon state={p.lineState} size={12} />
              <span className="truncate">{p.name}</span>
            </span>
          ))
        )}
      </span>
      <span role="cell" className="text-xs text-fg-2">
        {placeholder ? null : last ? formatRelative(last, now, locale) : row.plans.length > 0 ? t('never') : t('none')}
      </span>
      <span role="cell" className="num text-xs text-fg-2">
        {placeholder ? null : next ? formatNextRun(next, now, locale) : t('none')}
      </span>
    </motion.div>
  );
}
