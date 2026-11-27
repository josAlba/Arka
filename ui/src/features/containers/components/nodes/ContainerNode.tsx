/**
 * A container (SDD §14.8): name, `image:tag`, status with icon and text, health, uptime,
 * restarts and published ports; with live data, CPU % and memory used/limit as
 * interpolated bars with a 10-minute sparkline, and the network ↓↑. Every figure uses
 * tabular numbers. ⇧ + click picks it for "Nuevo grupo con la selección".
 */
import type { Node, NodeProps } from '@xyflow/react';
import { ArrowDown, ArrowUp, MoreHorizontal, RotateCcw } from 'lucide-react';
import { memo, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { identityTones } from '@/design-system/identity';
import { Menu } from '@/design-system/primitives';
import { useTheme } from '@/design-system/useTheme';
import { NodeCard } from '@/features/schematic/components/nodes/NodeCard';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useContainerLive, useContainerMap } from '@/lib/ipc-containers';
import { SIZE, type ContainerNodeData } from '../../model/graph';
import { memory, percent, rate, shortUptime } from '../../model/format';
import { STATUS_META, effectiveStatus, metricsProblem } from '../../model/status';
import { useContainersUi } from '../../store';
import { useMoveContainer } from '../../hooks/useMoveContainer';
import { MetricBar } from '../MetricBar';
import { Sparkline } from '../Sparkline';
import { LiveDot, StatusLabel } from '../StatusLabel';

export type ContainerFlowNode = Node<ContainerNodeData, 'ccontainer'>;

const EMPTY: never[] = [];

function ContainerNodeImpl({ data }: NodeProps<ContainerFlowNode>) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const { theme } = useTheme();
  const now = useNow(10_000);
  const { container: c, live, serverName, group } = data;
  const sample = useContainerLive((s) => s.latest[c.id]);
  const series = useContainerLive((s) => s.series[c.id] ?? EMPTY);
  const hotSince = useContainerLive((s) => s.hotSince[c.id]);
  const picked = useContainersUi((s) => s.picked.some((p) => p.containerId === c.id));
  const selected = useContainersUi((s) => s.selected?.containerId === c.id);
  const { data: map } = useContainerMap();
  const move = useMoveContainer();
  const problem = live ? metricsProblem(sample, hotSince, now) : null;
  const status = effectiveStatus(c, problem);
  const meta = STATUS_META[status];
  const tones = identityTones(group?.hue ?? null, theme);
  const cpu = useMemo(() => series.map((s) => s.cpuPercent), [series]);

  const detail =
    c.state === 'exited'
      ? [t('container.exit', { code: c.exitCode ?? 0 }), c.oomKilled ? t('container.oom') : null].filter(Boolean).join(' · ')
      : c.health !== 'none'
        ? t(`health.${c.health}`)
        : null;
  const uptime = c.state === 'running' && c.startedAt ? shortUptime(now - Date.parse(c.startedAt), locale) : null;
  const label = c.restarts > 0 ? t('container.ariaRestarts', { name: c.name, status: t(`status.${status}`), count: c.restarts }) : t('container.aria', { name: c.name, status: t(`status.${status}`) });

  const groups = map?.groups ?? [];
  const menu = [
    ...groups
      .filter((g) => g.id !== c.groupId)
      .map((g, i) => ({
        key: g.id,
        label: `${t('container.moveTo')} · ${g.name}`,
        separatorBefore: i === 0,
        onSelect: () => move({ kind: 'container', serverId: c.serverId, name: c.name }, g.id, c.name, g.name),
      })),
    ...(c.groupId
      ? [{ key: 'none', label: `${t('container.moveTo')} · ${t('groups.ungrouped')}`, onSelect: () => move({ kind: 'container', serverId: c.serverId, name: c.name }, null, c.name, null) }]
      : []),
  ];

  const height = live ? SIZE.container.height : SIZE.containerCompact.height;
  return (
    <NodeCard
      width={SIZE.container.width}
      height={height}
      tones={tones}
      state={meta.line}
      edgeStrength={group ? 'strong' : 'subtle'}
      lit
      halo={selected}
      source={false}
      target
      opacity={live ? 1 : 0.5}
      desaturate={!live}
      shakeKey={status === 'failed' && live ? 1 : null}
      className={cx(picked && 'ring-2 ring-accent/70')}
      label={label}
    >
      <div className="flex h-full flex-col gap-1 py-2.5 pr-2.5 pl-4" data-testid={`container-${c.name}`} data-status={status}>
        <div className="flex shrink-0 items-center gap-2">
          <LiveDot status={live ? status : 'noData'} />
          <h3 className="min-w-0 flex-1 truncate text-sm font-semibold text-fg-1">{c.name}</h3>
          {serverName && <span className="max-w-[92px] shrink-0 truncate rounded-[5px] bg-hover px-1.5 text-[11px] text-fg-2">{serverName}</span>}
          {group && !serverName && (
            <span className="size-2 shrink-0 rounded-full" style={{ background: tones.base }} title={group.name} aria-label={group.name} />
          )}
          {menu.length > 0 && (
            <span className="nodrag" onClick={(e) => e.stopPropagation()}>
              <Menu
                trigger={
                  <button type="button" aria-label={t('container.menu', { name: c.name })} className="grid size-6 place-items-center rounded-[6px] text-fg-3 hover:bg-hover hover:text-fg-1">
                    <MoreHorizontal size={14} aria-hidden />
                  </button>
                }
                items={menu}
              />
            </span>
          )}
        </div>
        <p className="shrink-0 truncate font-mono text-[11px] text-fg-3" title={c.image}>
          {c.image}
        </p>
        <div className="flex min-w-0 shrink-0 items-center gap-1.5 text-xs">
          <StatusLabel status={status} size={12} className="shrink-0" />
          {problem && <span className="truncate text-warn">· {t(problem === 'hot' ? 'container.hot' : 'container.memHigh')}</span>}
          {!problem && detail && <span className="truncate text-fg-3">· {detail}</span>}
          {uptime && <span className="num shrink-0 text-fg-3">· {uptime}</span>}
          {c.restarts > 0 && (
            <span className="num ml-auto inline-flex shrink-0 items-center gap-1 text-warn">
              <RotateCcw size={11} aria-hidden />
              {c.restarts}
            </span>
          )}
        </div>
        {live && sample ? (
          <div className="mt-auto grid shrink-0 grid-cols-[28px_1fr_auto] items-center gap-x-2 gap-y-1 text-[11px]">
            <span className="text-fg-3">{t('container.cpu')}</span>
            <div className="flex items-center gap-2">
              <MetricBar fraction={sample.cpuPercent / 100} tone={sample.cpuPercent > 90 ? 'warn' : 'ok'} label={`${t('container.cpu')} ${percent(sample.cpuPercent, locale)}`} />
              <Sparkline values={cpu} max={100} width={54} height={14} color={sample.cpuPercent > 90 ? 'var(--line-warn)' : 'var(--line-active)'} label={t('panel.cpu')} />
            </div>
            <span className="num text-right text-fg-2">{percent(sample.cpuPercent, locale)}</span>
            <span className="text-fg-3">{t('container.mem')}</span>
            <MetricBar
              fraction={sample.memoryLimitBytes ? sample.memoryBytes / sample.memoryLimitBytes : 0}
              tone={problem === 'memory' ? 'warn' : 'ok'}
              label={`${t('container.mem')} ${memory(sample.memoryBytes, sample.memoryLimitBytes, locale)}`}
            />
            <span className="num text-right text-fg-2">{memory(sample.memoryBytes, sample.memoryLimitBytes, locale)}</span>
            <span className="text-fg-3">{t('container.net')}</span>
            <span className="num col-span-2 flex min-w-0 items-center gap-2 whitespace-nowrap text-fg-2">
              <span className="inline-flex items-center gap-0.5"><ArrowDown size={10} aria-hidden />{rate(sample.netRxBps, locale)}</span>
              <span className="inline-flex items-center gap-0.5"><ArrowUp size={10} aria-hidden />{rate(sample.netTxBps, locale)}</span>
              {c.ports[0] && <span className="ml-auto min-w-0 truncate font-mono text-fg-3" title={c.ports.join(' ')}>{c.ports.join(' ')}</span>}
            </span>
          </div>
        ) : (
          <p className="mt-auto shrink-0 truncate text-[11px] text-fg-3">
            {live ? (c.ports.length ? c.ports.join(' ') : '') : `${t('container.noLive')} · ${formatRelative(c.changedAt, now, locale)}`}
          </p>
        )}
      </div>
    </NodeCard>
  );
}

export const ContainerNode = memo(ContainerNodeImpl);
