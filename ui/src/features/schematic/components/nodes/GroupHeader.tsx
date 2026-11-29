/**
 * Header of a group container (SDD §14.3 "Grupos de servidores"): colour dot, name,
 * "4 servidores · 7 tareas", aggregated state (icon + text) and the group actions
 * (Copiar todo ahora, Activar/Pausar, plegar y menú). The left part is the drag handle that
 * reorders the groups.
 */
import { ChevronDown, GripVertical, MoreHorizontal, Play, RotateCcw } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, IconButton, Menu, Switch, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { GroupDot } from '@/features/servers/components/groups/GroupDot';
import { groupMenuItems } from '@/features/servers/components/groups/groupMenu';
import { useGroupActions } from '@/features/servers/components/groups/useGroupActions';
import { useGroupDialogs } from '@/features/servers/groupDialogs';
import type { LineState, ServerGroupDto } from '@/lib/contracts';
import { useLayoutReset } from '../../hooks/useLayoutReset';
import { customizedGroups } from '../../model/personalLayout';
import { useSchematicUi } from '../../store';
import { StateIcon } from '../StateIcon';

export interface GroupHeaderProps {
  group: ServerGroupDto | null;
  serverCount: number;
  taskCount: number;
  aggregate: LineState;
  folded: boolean;
  onToggleFold?: () => void;
  /** Compact variant (folded node): no counts row inline. */
  compact?: boolean;
  /** The grip that reorders the groups (Convergente). Radial has no column to reorder. */
  reorderable?: boolean;
  /** Compact, with the aggregated state as an icon (its text in the tooltip and for readers). */
  stateBadge?: boolean;
}

export function GroupHeader({
  group,
  serverCount,
  taskCount,
  aggregate,
  folded,
  onToggleFold,
  compact = false,
  reorderable = true,
  stateBadge = false,
}: GroupHeaderProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const actions = useGroupActions();
  const openDialog = useGroupDialogs((s) => s.open);
  const name = group?.name ?? t('groups.ungrouped');
  const allEnabled = group !== null && group.planCount > 0 && group.enabledPlanCount === group.planCount;
  // "Restablecer solo este grupo" (SDD §14.3 "Disposición personal"), when it was moved.
  const moved = useSchematicUi((s) => group !== null && customizedGroups(s.layout).includes(group.id));
  const resetLayout = useLayoutReset(true);

  return (
    <div className="flex h-12 items-center gap-2.5 pr-2.5 pl-2" style={{ pointerEvents: 'auto' }}>
      <div
        className={
          group && reorderable
            ? 'group-drag-handle flex min-w-0 flex-1 cursor-grab items-center gap-2 active:cursor-grabbing'
            : 'flex min-w-0 flex-1 items-center gap-2 pl-2'
        }
        title={group && reorderable ? t('groups.header.drag', { name }) : undefined}
      >
        {group && reorderable && <GripVertical size={14} aria-hidden className="shrink-0 text-fg-3" />}
        <GroupDot identity={group?.identity ?? null} size={group ? 24 : 10} icon />
        <h3 className={`${stateBadge ? 'max-w-[150px]' : 'max-w-[240px]'} shrink-0 truncate text-[15px] font-semibold tracking-[-0.01em] text-fg-1`}>{name}</h3>
        {compact && stateBadge && (
          <span
            className="flex shrink-0 items-center gap-1 text-xs whitespace-nowrap text-fg-2"
            title={`${t('groups.servers', { count: serverCount })} · ${t('groups.tasks', { count: taskCount })}`}
          >
            {taskCount > 0 ? <StateIcon state={aggregate} size={12} /> : null}
            {taskCount > 0 ? t(`lineState.${aggregate}`) : t('groups.servers', { count: serverCount })}
          </span>
        )}
        {!compact && (
          <span className="num min-w-0 truncate text-xs whitespace-nowrap text-fg-3">
            {t('groups.servers', { count: serverCount })} · {t('groups.tasks', { count: taskCount })}
          </span>
        )}
        {!compact && taskCount > 0 && (
          <span className="ml-1 flex shrink-0 items-center gap-1.5 text-xs whitespace-nowrap text-fg-2">
            <StateIcon state={aggregate} size={12} />
            {t(`lineState.${aggregate}`)}
          </span>
        )}
      </div>
      {group && !compact && group.planCount > 0 && (
        <Button
          size="sm"
          variant="ghost"
          className="nodrag shrink-0"
          icon={<Play size={12} aria-hidden />}
          aria-label={t('groups.header.runAllOf', { name })}
          disabled={actions.running || group.enabledPlanCount === 0}
          onClick={(e) => {
            e.stopPropagation();
            actions.runAll(group);
          }}
        >
          {t('groups.header.runAll')}
        </Button>
      )}
      {group && group.planCount > 0 && !compact && (
        <Switch checked={allEnabled} onCheckedChange={(v) => actions.setAllEnabled(group, v)} label={t('groups.header.toggleAll', { name })} />
      )}
      {group && onToggleFold && (
        <Tooltip content={t(folded ? 'groups.header.expand' : 'groups.header.collapse', { name })}>
          <button
            type="button"
            className="nodrag grid size-7 shrink-0 place-items-center rounded-[7px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
            aria-expanded={!folded}
            aria-label={t(folded ? 'groups.header.expand' : 'groups.header.collapse', { name })}
            onClick={(e) => {
              e.stopPropagation();
              onToggleFold();
            }}
          >
            <motion.span animate={{ rotate: folded ? -90 : 0 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
              <ChevronDown size={15} aria-hidden />
            </motion.span>
          </button>
        </Tooltip>
      )}
      {group && (
        <span className="nodrag shrink-0">
          <Menu
            trigger={<IconButton size="sm" label={t('groups.header.menu', { name })} icon={<MoreHorizontal size={15} />} tooltip={false} />}
            items={[
              ...groupMenuItems(t, group, openDialog, (enabled) => actions.setAllEnabled(group, enabled)),
              ...(moved
                ? [
                    {
                      key: 'reset-layout',
                      label: t('schematic.layout.resetThisGroup'),
                      icon: <RotateCcw size={14} />,
                      onSelect: () => resetLayout({ kind: 'group', key: group.id }),
                      separatorBefore: true,
                    },
                  ]
                : []),
            ]}
          />
        </span>
      )}
    </div>
  );
}
