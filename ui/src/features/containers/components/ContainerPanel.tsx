/**
 * The side panel of a container (SDD §14.8): 10 minutes of CPU, memory, network and I/O,
 * ports, mounts, networks, labels, the last healthcheck and its history of transitions.
 * **No environment variables.** Phase 3: the actions (restart, stop, start, logs) with their
 * confirmation, the 24 h / 7 d / 30 d history and the backup tasks of a database container.
 */
import { Activity, HardDrive, History, Network, Tag, X } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, IconButton } from '@/design-system/primitives';
import { SidePanel } from '@/features/schematic/components/panel/SidePanel';
import { formatDateTime, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useContainerDetail, useContainerLive, useContainerMap, useContainerMetricsHistory } from '@/lib/ipc-containers';
import { memory, percent, rate } from '../model/format';
import { effectiveStatus, metricsProblem } from '../model/status';
import { useContainersUi } from '../store';
import { useMoveContainer } from '../hooks/useMoveContainer';
import { ActionsSection } from './panel/ActionsSection';
import { BackupsSection } from './panel/BackupsSection';
import { HistorySection } from './panel/HistorySection';
import { Section } from './panel/Section';
import { Sparkline } from './Sparkline';
import { StatusLabel } from './StatusLabel';

const EMPTY: never[] = [];
const EMPTY_PLANS: never[] = [];

function Chart({ label, value, values, max, color }: { label: string; value: string; values: number[]; max?: number; color: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-sm bg-bg-2 px-3 py-2">
      <span className="truncate text-[11px] text-fg-3">{label}</span>
      <span className="num truncate text-xs font-medium whitespace-nowrap text-fg-1" title={value}>
        {value}
      </span>
      <Sparkline values={values} {...(max !== undefined ? { max } : {})} width={170} height={34} color={color} label={label} />
    </div>
  );
}

export function ContainerPanel() {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const now = useNow(10_000);
  const selected = useContainersUi((s) => s.selected);
  const select = useContainersUi((s) => s.select);
  const { data: map } = useContainerMap();
  const { data: detail, isError } = useContainerDetail(selected?.serverId ?? null, selected?.containerId ?? null);
  useContainerMetricsHistory(selected?.serverId ?? null);
  const series = useContainerLive((s) => (selected ? (s.series[selected.containerId] ?? EMPTY) : EMPTY));
  const hotSince = useContainerLive((s) => (selected ? s.hotSince[selected.containerId] : undefined));
  const move = useMoveContainer();
  const fromMap = map?.containers.find((c) => c.id === selected?.containerId);
  const c = detail?.container ?? fromMap;
  const server = map?.servers.find((s) => s.id === selected?.serverId);
  const charts = useMemo(
    () => ({
      cpu: series.map((s) => s.cpuPercent),
      mem: series.map((s) => s.memoryBytes),
      net: series.map((s) => s.netRxBps + s.netTxBps),
      io: series.map((s) => s.blockReadBps + s.blockWriteBps),
    }),
    [series],
  );
  if (!selected || !c) return null;
  const last = series.at(-1);
  const live = server?.live ?? false;
  const status = effectiveStatus(c, live ? metricsProblem(last, hotSince, now) : null);

  return (
    <SidePanel origin={null} label={c.name}>
      <header className="flex items-start gap-3 px-5 pt-5 pb-4">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-lg font-semibold tracking-[-0.01em] text-fg-1">{c.name}</h2>
          <p className="truncate font-mono text-xs text-fg-3">{c.image}</p>
          <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
            <StatusLabel status={status} />
            {server && <span className="text-fg-3">· {t('container.server', { name: server.name })}</span>}
            {c.restarts > 0 && <span className="num text-warn">· {t('container.restarts', { count: c.restarts })}</span>}
          </div>
        </div>
        <IconButton size="sm" variant="ghost" label={t('panel.close')} icon={<X size={15} />} onClick={() => select(null)} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto" data-testid="container-panel">
        {server && (
          <ActionsSection
            container={c}
            serverName={server.name}
            available={detail?.actionsAvailable ?? false}
            paused={map?.paused ?? false}
            backupPlans={detail?.backupPlans ?? EMPTY_PLANS}
          />
        )}
        <Section title={t('panel.metrics')} icon={<Activity size={12} aria-hidden />}>
          {live && last ? (
            <div className="grid grid-cols-2 gap-2">
              <Chart label={t('panel.cpu')} value={percent(last.cpuPercent, locale)} values={charts.cpu} max={100} color="var(--line-active)" />
              <Chart label={t('panel.memory')} value={memory(last.memoryBytes, last.memoryLimitBytes, locale)} values={charts.mem} {...(last.memoryLimitBytes ? { max: last.memoryLimitBytes } : {})} color="var(--info)" />
              <Chart label={t('panel.network')} value={`${rate(last.netRxBps, locale)} · ${rate(last.netTxBps, locale)}`} values={charts.net} color="var(--line-active)" />
              <Chart label={t('panel.disk')} value={`${rate(last.blockReadBps, locale)} · ${rate(last.blockWriteBps, locale)}`} values={charts.io} color="var(--fg-2)" />
            </div>
          ) : (
            <p className="text-sm text-fg-3">{t('panel.noLive')}</p>
          )}
        </Section>
        <HistorySection serverId={c.serverId} name={c.name} />
        {detail && (detail.dbEngine || detail.backupPlans.length > 0) && (
          <BackupsSection container={c} {...(detail.dbEngine ? { engine: detail.dbEngine } : {})} plans={detail.backupPlans} />
        )}
        {map && map.groups.length > 0 && (
          <Section title={t('panel.group')}>
            <select
              className="h-8 rounded-sm border border-border-2 bg-bg-2 px-2 text-sm text-fg-1"
              aria-label={t('panel.group')}
              value={c.groupId ?? ''}
              onChange={(e) => {
                const id = e.target.value || null;
                move({ kind: 'container', serverId: c.serverId, name: c.name }, id, c.name, map.groups.find((g) => g.id === id)?.name ?? null);
              }}
            >
              <option value="">{t('groups.ungrouped')}</option>
              {map.groups.map((g) => (
                <option key={g.id} value={g.id}>
                  {g.name}
                </option>
              ))}
            </select>
          </Section>
        )}
        {detail?.live ? (
          <>
            {detail.live.healthcheck && (
              <Section title={t('panel.healthcheck')}>
                <div className="flex flex-wrap items-center gap-2 text-sm">
                  <Badge tone={detail.live.healthcheck.status === 'unhealthy' ? 'warn' : 'ok'}>{t(`health.${detail.live.healthcheck.status}`)}</Badge>
                  {detail.live.healthcheck.failingStreak > 0 && <span className="text-warn">{t('panel.failingStreak', { count: detail.live.healthcheck.failingStreak })}</span>}
                </div>
                {detail.live.healthcheck.lastOutput && (
                  <pre className="max-h-24 overflow-auto rounded-sm bg-bg-2 px-3 py-2 font-mono text-[11px] whitespace-pre-wrap text-fg-2">{detail.live.healthcheck.lastOutput}</pre>
                )}
                {detail.live.healthcheck.lastCheckAt && (
                  <p className="text-xs text-fg-3">{t('panel.lastCheck', { when: formatRelative(detail.live.healthcheck.lastCheckAt, now, locale) })}</p>
                )}
              </Section>
            )}
            <Section title={t('panel.ports')} icon={<Network size={12} aria-hidden />}>
              <div className="flex flex-wrap gap-1.5 font-mono text-xs text-fg-2">
                {(detail.live.ports.length ? detail.live.ports : ['—']).map((p) => (
                  <span key={p} className="rounded-[5px] border border-border-1 px-1.5 py-0.5">{p}</span>
                ))}
              </div>
              <p className="text-xs text-fg-3">
                {t('panel.networks')}: <span className="font-mono text-fg-2">{detail.live.networks.join(', ') || '—'}</span>
              </p>
            </Section>
            {detail.live.mounts.length > 0 && (
              <Section title={t('panel.mounts')} icon={<HardDrive size={12} aria-hidden />}>
                <ul className="flex flex-col gap-1 font-mono text-xs text-fg-2">
                  {detail.live.mounts.map((m) => (
                    <li key={`${m.source}->${m.destination}`} className="truncate" title={`${m.source} → ${m.destination}`}>
                      <span className="text-fg-3">{m.kind}</span> {m.source} → {m.destination}
                      {m.readOnly ? ' (ro)' : ''}
                    </li>
                  ))}
                </ul>
              </Section>
            )}
            <Section title={t('panel.labels')} icon={<Tag size={12} aria-hidden />}>
              <dl className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-x-3 gap-y-1 font-mono text-[11px]">
                {detail.live.labels.slice(0, 20).map((l) => (
                  <div key={l.key} className="contents">
                    <dt className="truncate text-fg-3" title={l.key}>{l.key}</dt>
                    <dd className="truncate text-fg-2" title={l.value}>{l.value}</dd>
                  </div>
                ))}
              </dl>
              {detail.live.command && (
                <p className="text-xs text-fg-3">
                  {t('panel.command')}: <span className="font-mono text-fg-2">{detail.live.command}</span>
                </p>
              )}
              <p className="text-xs text-fg-3">{t('panel.noEnv')}</p>
            </Section>
          </>
        ) : detail?.liveError || isError ? (
          <Section title={t('panel.ports')}>
            <p className="text-sm text-err">{t('panel.liveError', { message: detail?.liveError ?? '' })}</p>
          </Section>
        ) : null}
        <Section title={t('panel.history')} icon={<History size={12} aria-hidden />}>
          {detail && detail.history.length > 0 ? (
            <ol className="flex flex-col gap-2">
              {detail.history.map((h) => (
                <li key={`${h.ts}-${h.message}`} className="flex flex-col text-sm">
                  <span className={h.level === 'error' ? 'text-err' : h.level === 'warn' ? 'text-warn' : 'text-fg-1'}>{h.message.replace(/`/g, '')}</span>
                  <span className="text-xs text-fg-3">{formatDateTime(h.ts, locale)}</span>
                </li>
              ))}
            </ol>
          ) : (
            <p className="text-sm text-fg-3">{t('panel.noHistory')}</p>
          )}
        </Section>
      </div>
    </SidePanel>
  );
}
