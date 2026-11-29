/**
 * Detail view of one database (`#/databases/<serverId>/<access>/<database>`, SDD §14.4), in the
 * layout of the task and server detail views: its tables with rows and sizes (live `BrowseSource`,
 * and the treemap of the resource panel), the tasks that copy it, the versions of the first one,
 * and the actions Copiar ahora, Crear tarea, Explorar el último volcado, Restaurar and Abrir tarea.
 */
import { ListPlus, Play, RotateCcw, SquareArrowOutUpRight, Telescope } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Badge, Button, Skeleton, Tooltip } from '@/design-system/primitives';
import { exploreVersion } from '@/features/data-explorer/entry';
import { restoreResource } from '@/features/restore/entry';
import { StateIcon } from '@/features/schematic/components/StateIcon';
import { Breakdown } from '@/features/schematic/components/panel/Breakdown';
import { VersionTimeline } from '@/features/schematic/components/panel/VersionTimeline';
import { useTaskActions } from '@/features/tasks/hooks/useTaskActions';
import { useTasksUi } from '@/features/tasks/store';
import { formatBytes, formatNextRun, formatNumber, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useBrowseSource, usePlanDetail, usePlans } from '@/lib/ipc';
import { DetailRow, DetailSection, DetailView, Fact } from '@/shell/DetailView';
import { ServerName } from '@/shell/IdentityMark';
import { EngineIcon } from '../components/engine';
import { useDatabaseLabel } from '../model/engine';
import { createPreset, parseDatabaseParam, useDatabaseRows } from '../hooks';
import { rowName } from '../model/table';

export default function DatabaseDetail({ param }: { param: string }) {
  const { t } = useTranslation('databases');
  const { t: tc } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const where = parseDatabaseParam(param);
  const { list, rows } = useDatabaseRows();
  const row = where ? rows.find((r) => r.server.id === where.serverId && r.access === where.access && rowName(r) === where.database && r.container === where.container) : undefined;
  const label = useDatabaseLabel();
  const plans = usePlans();
  const actions = useTaskActions();
  const openCreate = useTasksUi((s) => s.openCreate);
  const first = row?.plans[0];
  const firstPlan = plans.data?.find((p) => p.id === first?.id);
  const detail = usePlanDetail(first?.id ?? null);
  // Live: the tables of the database (a SQLite file: of the file); a container has no live access.
  const live = useBrowseSource(
    !row || row.access === 'docker' ? null : row.path ? { serverId: row.server.id, access: row.access, sqliteFile: row.path } : { serverId: row.server.id, access: row.access, path: row.database },
  );
  const newest = detail.data?.versions.find((v) => v.status === 'available');

  if (!row || !where) {
    const loading = !list.data || (where !== null && rows.some((r) => r.server.id === where.serverId && r.database === '' && r.live.kind === 'loading'));
    return (
      <DetailView fallback="databases" backLabel={t('title')} title={loading ? <Skeleton className="h-8 w-64" /> : t('detail.notFound')} testId="database-detail">
        {loading ? Array.from({ length: 4 }, (_, i) => <Skeleton key={i} className="h-40" />) : <p className="text-sm text-fg-2 lg:col-span-2">{t('detail.notFoundBody')}</p>}
      </DetailView>
    );
  }
  const tables = live.data?.kind === 'tables' ? live.data.tables : [];

  return (
    <DetailView
      fallback="databases"
      backLabel={t('title')}
      testId="database-detail"
      leading={
        <span className="grid size-12 shrink-0 place-items-center rounded-lg bg-hover text-fg-2">
          <EngineIcon engine={row.engine} container={row.container !== undefined} size={22} />
        </span>
      }
      title={<span className="num">{label(row.engine, row.database)}</span>}
      status={row.plans.length === 0 ? <Badge tone="warn">{t('noCopy')}</Badge> : <Badge tone="ok">{t('tasks', { count: row.plans.length })}</Badge>}
      subtitle={
        <>
          <button
            type="button"
            onClick={() => navigate('servers', row.server.id)}
            className="rounded-sm underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-accent"
          >
            <ServerName name={row.server.name} identity={row.server.identity} size={16} className="inline-flex items-center gap-1.5 text-fg-1" />
          </button>
          <span className="text-fg-3">
            {t(`engines.${row.engine}`)} {row.engineVersion ?? ''}
          </span>
          {row.container && <span className="text-fg-3">{t('inContainer', { name: row.container })}</span>}
        </>
      }
      actions={
        <>
          <Button variant="primary" icon={<Play size={14} aria-hidden />} disabled={!firstPlan || !firstPlan.enabled} onClick={() => firstPlan && actions.runNow(firstPlan)}>
            {t('detail.copyNow')}
          </Button>
          <Button icon={<ListPlus size={14} aria-hidden />} onClick={() => openCreate(row.server.id, createPreset(row))}>
            {t('createTask')}
          </Button>
          {newest ? (
            <Button icon={<Telescope size={14} aria-hidden />} onClick={() => exploreVersion(newest.id)}>
              {t('detail.explore')}
            </Button>
          ) : (
            <Tooltip content={t('detail.noDump')}>
              <span tabIndex={0} className="inline-flex">
                <Button icon={<Telescope size={14} aria-hidden />} disabled>
                  {t('detail.explore')}
                </Button>
              </span>
            </Tooltip>
          )}
          <Button icon={<RotateCcw size={14} aria-hidden />} disabled={!first} onClick={() => first && restoreResource(row.server.id, first.id)}>
            {t('detail.restore')}
          </Button>
          <Button icon={<SquareArrowOutUpRight size={14} aria-hidden />} disabled={!first} onClick={() => first && navigate('tasks', first.id)}>
            {t('detail.openTask')}
          </Button>
        </>
      }
    >
      <DetailSection title={t('detail.facts')} index={0} testId="database-facts">
        <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
          <Fact label={t('detail.engine')}>
            {t(`engines.${row.engine}`)} <span className="num text-fg-3">{row.engineVersion ?? ''}</span>
          </Fact>
          <Fact label={t('detail.access')}>{tc(`access.${row.access}`)}</Fact>
          {row.path && (
            <Fact label={t('detail.path')}>
              <span className="num break-all">{row.path}</span>
            </Fact>
          )}
          <Fact label={t('detail.size')}>
            <span className="num">{row.live.kind === 'ok' && row.live.sizeBytes !== undefined ? formatBytes(row.live.sizeBytes, locale) : t('none')}</span>
          </Fact>
          <Fact label={t('detail.tableCount')}>
            <span className="num">{row.live.kind === 'ok' && row.live.tableCount !== undefined ? formatNumber(row.live.tableCount, locale) : t('none')}</span>
          </Fact>
        </dl>
      </DetailSection>

      <DetailSection title={t('detail.coverage')} index={1} testId="database-coverage">
        {row.plans.length === 0 ? (
          <div className="flex flex-col items-start gap-3">
            <p className="text-sm text-fg-3">{t('detail.noCoverage')}</p>
            <Button size="sm" icon={<ListPlus size={13} aria-hidden />} onClick={() => openCreate(row.server.id, createPreset(row))}>
              {t('createTask')}
            </Button>
          </div>
        ) : (
          <ul className="flex flex-col gap-0.5">
            {row.plans.map((p) => (
              <DetailRow key={p.id} label={tc('tasks.detail.open', { name: p.name })} onOpen={() => navigate('tasks', p.id)} testId="database-plan">
                <StateIcon state={p.lineState} size={13} />
                <span className="min-w-0 flex-1 truncate text-fg-1">{p.name}</span>
                <span className="shrink-0 text-xs text-fg-3">{p.lastRun ? formatRelative(p.lastRun.at, now, locale) : t('never')}</span>
                <span className="num shrink-0 text-xs text-fg-3">{p.nextRunAt ? formatNextRun(p.nextRunAt, now, locale) : ''}</span>
              </DetailRow>
            ))}
          </ul>
        )}
      </DetailSection>

      <DetailSection title={t('detail.tables')} index={2} wide testId="database-tables">
        {row.access === 'docker' ? (
          <p className="text-sm text-fg-3">{t('detail.containerNoLive')}</p>
        ) : live.isError ? (
          <p className="text-sm text-err">{t('unreadable', { message: live.error instanceof Error ? live.error.message : String(live.error) })}</p>
        ) : !live.data ? (
          <p className="text-sm text-fg-3">{t('detail.tablesLoading')}</p>
        ) : tables.length === 0 ? (
          <p className="text-sm text-fg-3">{t('detail.noTables')}</p>
        ) : (
          <div className="grid grid-cols-1 gap-6 lg:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]">
            <div>
              <h3 className="mb-2 text-xs text-fg-3">{t('detail.tablesSize')}</h3>
              <Breakdown items={tables.slice(0, 12).map((x) => ({ label: x.name, bytes: x.sizeBytes, ...(x.rows !== undefined ? { items: x.rows } : {}) }))} />
            </div>
            <table className="w-full text-sm">
              <thead>
                <tr className="text-left text-xs text-fg-3">
                  <th className="pb-2 font-normal">{t('detail.tableName')}</th>
                  <th className="pb-2 text-right font-normal">{t('detail.rows')}</th>
                  <th className="pb-2 text-right font-normal">{t('detail.size')}</th>
                </tr>
              </thead>
              <tbody>
                {tables.slice(0, 50).map((x) => (
                  <tr key={x.name} className="border-t border-border-1">
                    <td className="num truncate py-1.5 text-fg-1">{x.name}</td>
                    <td className="num py-1.5 text-right text-fg-2">{x.rows !== undefined ? formatNumber(x.rows, locale) : t('none')}</td>
                    <td className="num py-1.5 text-right text-fg-2">{formatBytes(x.sizeBytes, locale)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </DetailSection>

      <DetailSection title={t('detail.versions')} index={3} wide testId="database-versions">
        {!first ? (
          <p className="text-sm text-fg-3">{t('detail.noVersions')}</p>
        ) : detail.data ? (
          <VersionTimeline versions={detail.data.versions} />
        ) : (
          <Skeleton className="h-24" />
        )}
      </DetailSection>
    </DetailView>
  );
}
