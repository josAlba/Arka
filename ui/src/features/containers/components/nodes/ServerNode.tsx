/**
 * A server of the Containers tab (SDD §14.8): identity, Docker version, the switch of its
 * monitoring and, always, whether there is a connection ("● monitorizando · 2 s",
 * "◌ conectando…", "○ monitorización desactivada", "✕ Docker no responde: …").
 * Without live data it is drawn with the last known inventory at 50 %.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { ChevronRight, CircleDashed, CircleOff, CircleX, PauseCircle, Radio, WifiOff } from 'lucide-react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, Tooltip } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { NodeCard } from '@/features/schematic/components/nodes/NodeCard';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { DEFAULT_DOCKER_SOCKET } from '@/lib/contracts-containers';
import { useContainerLive, useSetContainerMonitoring } from '@/lib/ipc-containers';
import { errorText } from '@/lib/errors';
import { IdentityMark } from '@/shell/IdentityMark';
import { useToasts } from '@/shell/toasts';
import { SIZE, type ServerNodeData } from '../../model/graph';
import { STATUS_META } from '../../model/status';
import { useContainersUi } from '../../store';
import { MonitoringSwitch } from '../MonitoringSwitch';
import { StatusLabel } from '../StatusLabel';

export type ContainerServerFlowNode = Node<ServerNodeData, 'cserver'>;

function seconds(ms: number | undefined, locale: string): string {
  if (!ms) return '';
  const s = Math.round(ms / 1000);
  return new Intl.NumberFormat(locale, { style: 'unit', unit: s >= 60 ? 'minute' : 'second', unitDisplay: 'narrow' }).format(s >= 60 ? s / 60 : s);
}

function ServerNodeImpl({ data }: NodeProps<ContainerServerFlowNode>) {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  const locale = useLocale();
  const now = useNow(30_000);
  const { reduced } = useMotionPreference();
  const { server, folded, status, count } = data;
  const tones = useIdentityTones(server.identity.hue);
  const connection = useContainerLive((s) => s.connection[server.id]);
  const toggleFold = useContainersUi((s) => s.toggleFold);
  const setMode = useSetContainerMonitoring();
  const toast = useToasts((s) => s.push);
  const paused = data.paused;

  const change = (mode: Parameters<typeof setMode.mutate>[0]['mode']) =>
    setMode.mutate(
      { serverId: server.id, mode },
      {
        onSuccess: () => toast({ tone: 'ok', text: t('monitoring.changed', { name: server.name, mode: t(`monitoring.${mode}`) }) }),
        onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, e) }) }),
      },
    );

  const reason = server.unreachableReason ? t(`reason.${server.unreachableReason}`, { socket: DEFAULT_DOCKER_SOCKET }) : '';
  const inventory = server.observedAt
    ? t('server.lastInventory', { when: formatRelative(server.observedAt, now, locale) })
    : t('server.noInventory');

  // The connection line: always says whether there is one.
  let line: { icon: typeof Radio; text: string; tone: string; spin?: boolean };
  if (paused) line = { icon: PauseCircle, text: t('server.pausedState'), tone: 'text-fg-3' };
  else if (server.monitoring === 'off') line = { icon: CircleOff, text: t('server.off'), tone: 'text-fg-3' };
  else if (server.health === 'offline') line = { icon: WifiOff, text: t('server.offline'), tone: 'text-fg-3' };
  else if (server.reachability === 'unreachable' || connection?.status === 'unreachable')
    line = { icon: CircleX, text: t('server.unreachable', { reason: reason || t(`reason.${connection?.reason ?? 'network'}`) }), tone: 'text-err' };
  else if (connection?.status === 'connecting') line = { icon: CircleDashed, text: t('server.connecting'), tone: 'text-fg-2', spin: true };
  else if (connection?.status === 'live')
    line = {
      icon: Radio,
      text:
        (connection.intervalMs ?? 0) >= 60_000
          ? t('server.liveBackground', { interval: seconds(connection.intervalMs, locale) })
          : t('server.live', { interval: seconds(connection.intervalMs ?? 2000, locale) }),
      tone: 'text-ok',
    };
  else line = { icon: CircleDashed, text: t('server.idle'), tone: 'text-fg-3' };
  const LineIcon = line.icon;
  const engine = connection?.engine;

  return (
    <NodeCard
      width={SIZE.server.width}
      height={SIZE.server.height}
      tones={tones}
      state={STATUS_META[status].line}
      edgeStrength={folded ? 'strong' : 'subtle'}
      lit
      opacity={server.live ? 1 : 0.5}
      desaturate={!server.live}
      label={t('server.aria', { name: server.name, state: line.text, count })}
    >
      <div className="flex h-full flex-col gap-1.5 py-3 pr-3 pl-5" data-testid={`container-server-${server.name}`}>
        <div className="flex items-center gap-2">
          <IdentityMark identity={server.identity} size={26} state={STATUS_META[status].line} badge />
          <div className="min-w-0 flex-1">
            <h2 className="truncate text-[15px] font-semibold tracking-[-0.01em] text-fg-1">{server.name}</h2>
          </div>
          <MonitoringSwitch value={server.monitoring} name={server.name} onChange={change} disabled={setMode.isPending} />
          <Tooltip content={t(folded ? 'server.unfold' : 'server.fold', { name: server.name })}>
            <button
              type="button"
              className="nodrag grid size-6 place-items-center rounded-[6px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
              aria-expanded={!folded}
              aria-label={t(folded ? 'server.unfold' : 'server.fold', { name: server.name })}
              onClick={(e) => {
                e.stopPropagation();
                toggleFold(server.id);
              }}
            >
              <motion.span animate={{ rotate: folded ? 0 : 90 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
                <ChevronRight size={15} aria-hidden />
              </motion.span>
            </button>
          </Tooltip>
        </div>
        <div className="num flex items-center gap-1.5 truncate pl-[34px] text-xs text-fg-3">
          <span className="shrink-0">{server.engineVersion ? t('server.docker', { version: server.engineVersion }) : t('server.dockerUnknown')}</span>
          <span aria-hidden>·</span>
          <span className="truncate font-sans">{t('server.containers', { count })}</span>
        </div>
        <div className={`flex min-w-0 items-center gap-1.5 pl-[34px] text-xs ${line.tone}`}>
          <LineIcon size={12} aria-hidden className={line.spin && !reduced ? 'loop-spin shrink-0' : 'shrink-0'} />
          <span className="truncate" title={line.text}>
            {line.text}
          </span>
        </div>
        <div className="mt-auto flex items-center justify-between gap-2 pl-[34px] text-xs">
          {server.monitoring === 'off' && !paused ? (
            <>
              <span className="truncate text-fg-3">{inventory}</span>
              <Button size="sm" variant="secondary" className="nodrag" onClick={(e) => { e.stopPropagation(); change('onDemand'); }}>
                {t('server.activate')}
              </Button>
            </>
          ) : folded ? (
            <StatusLabel status={status} />
          ) : !server.live ? (
            <span className="truncate text-fg-3">{inventory}</span>
          ) : engine ? (
            <span className="num truncate text-fg-3">
              {t('server.host', { cpus: engine.cpus, memory: formatBytes(engine.memoryBytes, locale) })}
              {engine.viaCli ? ` · ${t('server.viaCli')}` : ''}
            </span>
          ) : null}
        </div>
      </div>
    </NodeCard>
  );
}

export const ContainerServerNode = memo(ServerNodeImpl);
