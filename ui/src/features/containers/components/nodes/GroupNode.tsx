/**
 * A user group in the by-group view (SDD §14.8): its colour (left edge and dot), icon,
 * name, "9/10 en marcha", the aggregated status and the sum of CPU and memory. It lights
 * up (`instant`) while a container is dragged over it. "Sin grupo" is always last.
 */
import type { Node, NodeProps } from '@xyflow/react';
import { ChevronRight, Inbox, MoreHorizontal, Pencil, Plus, Trash2 } from 'lucide-react';
import { motion } from 'motion/react';
import { memo } from 'react';
import { useTranslation } from 'react-i18next';
import { identityTones } from '@/design-system/identity';
import { instant, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Menu } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { NodeCard } from '@/features/schematic/components/nodes/NodeCard';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useContainerLive } from '@/lib/ipc-containers';
import { IdentityMark } from '@/shell/IdentityMark';
import { SIZE, type GroupNodeData } from '../../model/graph';
import { percent } from '../../model/format';
import { STATUS_META } from '../../model/status';
import { useContainersUi } from '../../store';
import { useDropTarget } from '../../hooks/useDropTarget';
import { StatusLabel } from '../StatusLabel';

export type ContainerGroupFlowNode = Node<GroupNodeData, 'cgroup'>;

function GroupNodeImpl({ data, id }: NodeProps<ContainerGroupFlowNode>) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const { theme } = useTheme();
  const { reduced } = useMotionPreference();
  const { group, containers, status, folded } = data;
  const tones = identityTones(group?.hue ?? null, theme);
  const toggleFold = useContainersUi((s) => s.toggleFold);
  const edit = useContainersUi((s) => s.edit);
  const over = useDropTarget((s) => s.over === id);
  const ids = containers.map((c) => c.id);
  const usage = useContainerLive((s) => {
    let cpu = 0;
    let mem = 0;
    for (const cid of ids) {
      const m = s.latest[cid];
      if (m) {
        cpu += m.cpuPercent;
        mem += m.memoryBytes;
      }
    }
    return `${Math.round(cpu * 10)}|${mem}`;
  });
  const [cpu, mem] = usage.split('|').map(Number);
  const running = containers.filter((c) => c.state === 'running').length;
  const name = group?.name ?? t('groups.ungrouped');
  const key = `g:${group?.id ?? '__ungrouped__'}`;
  return (
    <motion.div
      animate={{ scale: over && !reduced ? 1.03 : 1 }}
      transition={reduced ? reducedPreset : instant}
      data-testid={`container-group-${name}`}
      data-drop={over ? 'over' : undefined}
    >
      <NodeCard
        width={SIZE.group.width}
        height={SIZE.group.height}
        tones={tones}
        state={over ? 'copying' : STATUS_META[status].line}
        edgeStrength={group ? 'strong' : 'subtle'}
        halo={over}
        lit
        label={t('groups.aria', { name, running, total: containers.length, state: t(`status.${status}`) })}
      >
        <div className="flex h-full flex-col gap-1.5 py-3 pr-2.5 pl-5">
          <div className="flex items-center gap-2">
            {group ? (
              <IdentityMark identity={{ hue: group.hue, ...(group.icon ? { icon: group.icon } : {}) }} kind="group" size={24} />
            ) : (
              <span className="grid size-6 place-items-center rounded-full bg-hover text-fg-3">
                <Inbox size={13} aria-hidden />
              </span>
            )}
            <h2 className="min-w-0 flex-1 truncate text-[15px] font-semibold tracking-[-0.01em] text-fg-1">{name}</h2>
            {group && (
              <span className="nodrag" onClick={(e) => e.stopPropagation()}>
                <Menu
                  trigger={
                    <button type="button" aria-label={t('groups.edit')} className="grid size-6 place-items-center rounded-[6px] text-fg-3 hover:bg-hover hover:text-fg-1">
                      <MoreHorizontal size={14} aria-hidden />
                    </button>
                  }
                  items={[
                    { key: 'edit', label: t('groups.edit'), icon: <Pencil size={13} />, onSelect: () => edit(group.id) },
                    { key: 'delete', label: t('groups.delete'), icon: <Trash2 size={13} />, danger: true, separatorBefore: true, onSelect: () => edit(`delete:${group.id}`) },
                  ]}
                />
              </span>
            )}
            <button
              type="button"
              className="nodrag grid size-6 place-items-center rounded-[6px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
              aria-expanded={!folded}
              aria-label={t(folded ? 'server.unfold' : 'server.fold', { name })}
              onClick={(e) => {
                e.stopPropagation();
                toggleFold(key);
              }}
            >
              <motion.span animate={{ rotate: folded ? 0 : 90 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
                <ChevronRight size={15} aria-hidden />
              </motion.span>
            </button>
          </div>
          <div className="num flex min-w-0 items-center gap-1.5 pl-8 text-xs whitespace-nowrap text-fg-3">
            <span className="shrink-0">{t('groups.containers', { running, total: containers.length })}</span>
            {(cpu ?? 0) > 0 && (
              <>
                <span aria-hidden>·</span>
                <span className="truncate">{t('groups.usage', { cpu: percent((cpu ?? 0) / 10, locale), memory: formatBytes(mem ?? 0, locale) })}</span>
              </>
            )}
          </div>
          <div className="mt-auto pl-8 text-xs">
            {over ? <span className="text-ok">{t('groups.dropHere', { name })}</span> : <StatusLabel status={status} />}
          </div>
        </div>
      </NodeCard>
    </motion.div>
  );
}

export const ContainerGroupNode = memo(GroupNodeImpl);

/** "+ Nuevo grupo" at the end of the column. */
export const NewGroupNode = memo(function NewGroupNode() {
  const { t } = useTranslation('containers');
  const edit = useContainersUi((s) => s.edit);
  return (
    <button
      type="button"
      onClick={() => edit('new')}
      style={{ width: SIZE.ghost.width, height: SIZE.ghost.height }}
      className="nodrag flex items-center justify-center gap-2 rounded-md border border-dashed border-border-2 text-sm font-medium text-fg-2 transition-colors hover:border-accent hover:text-fg-1"
    >
      <Plus size={14} aria-hidden />
      {t('groups.newGroup')}
    </button>
  );
});
