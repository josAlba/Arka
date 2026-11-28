/**
 * A section of the Servers screen (SDD §14.4): a header with the group colour and actions,
 * then its server cards. The whole section is a drop zone: dropping a card moves the
 * server of group (the card travels with a shared-layout animation).
 */
import { ChevronDown, MoreHorizontal, Play } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type DragEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, IconButton, Menu, Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { StateIcon } from '@/features/schematic/components/StateIcon';
import type { ServerGroupDto } from '@/lib/contracts';
import { useGroupDialogs } from '../../groupDialogs';
import { GroupDot } from './GroupDot';
import { groupMenuItems } from './groupMenu';
import { useGroupActions } from './useGroupActions';

/** MIME type of a dragged server card. */
export const SERVER_DRAG_TYPE = 'application/x-arka-server';

export interface ServerGroupSectionProps {
  /** `null` = "Sin grupo". */
  group: ServerGroupDto | null;
  serverCount: number;
  taskCount: number;
  collapsed: boolean;
  onToggle: () => void;
  /** A server card was dropped here. */
  onDropServer: (serverId: string) => void;
  children: ReactNode;
}

export function ServerGroupSection({ group, serverCount, taskCount, collapsed, onToggle, onDropServer, children }: ServerGroupSectionProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const actions = useGroupActions();
  const openDialog = useGroupDialogs((s) => s.open);
  const [over, setOver] = useState(false);
  const name = group?.name ?? t('groups.ungrouped');
  const tones = useIdentityTones(group?.identity.hue);
  const color = group ? tones.base : 'var(--fg-3)';
  const allEnabled = group !== null && group.planCount > 0 && group.enabledPlanCount === group.planCount;
  const headingId = `section-${group?.id ?? 'ungrouped'}`;

  const accepts = (e: DragEvent) => e.dataTransfer.types.includes(SERVER_DRAG_TYPE);
  return (
    <section
      aria-labelledby={headingId}
      onDragOver={(e) => {
        if (!accepts(e)) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = 'move';
        if (!over) setOver(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as globalThis.Node | null)) setOver(false);
      }}
      onDrop={(e) => {
        setOver(false);
        const id = e.dataTransfer.getData(SERVER_DRAG_TYPE);
        if (!id) return;
        e.preventDefault();
        onDropServer(id);
      }}
      className={cx('relative rounded-[22px] border p-3 pt-2 transition-[background-color,border-color,box-shadow] duration-200', !group && 'border-dashed')}
      style={{
        borderColor: group ? (over ? color : `${color}52`) : `color-mix(in oklab, var(--fg-3) ${over ? 90 : 40}%, transparent)`,
        background: group ? (over ? tones.halo : tones.tint) : over ? 'var(--surface-hover)' : 'transparent',
        boxShadow: over && !reduced ? `0 0 0 3px ${tones.halo}` : undefined,
      }}
    >
      <header className="flex h-11 items-center gap-2.5 pr-1 pl-2">
        <button
          type="button"
          onClick={onToggle}
          aria-expanded={!collapsed}
          aria-label={t(collapsed ? 'groups.header.expand' : 'groups.header.collapse', { name })}
          className="grid size-7 place-items-center rounded-[7px] text-fg-3 transition-colors hover:bg-hover hover:text-fg-1"
        >
          <motion.span animate={{ rotate: collapsed ? -90 : 0 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
            <ChevronDown size={15} aria-hidden />
          </motion.span>
        </button>
        <GroupDot identity={group?.identity ?? null} size={group ? 26 : 10} icon />
        <h2 id={headingId} className="text-lg font-semibold tracking-[-0.01em] text-fg-1">
          {name}
        </h2>
        <span className="num text-xs text-fg-3">
          {t('groups.servers', { count: serverCount })} · {t('groups.tasks', { count: taskCount })}
        </span>
        {group && group.planCount > 0 && (
          <span className="ml-1 flex items-center gap-1.5 text-xs text-fg-2">
            <StateIcon state={group.state} size={12} />
            {t(`lineState.${group.state}`)}
          </span>
        )}
        <AnimatePresence>
          {over && (
            <motion.span
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : quick}
              className="ml-2 rounded-full border px-2.5 py-0.5 text-[11px] font-medium"
              style={{ borderColor: color, color }}
            >
              {t('groups.header.dropHere')}
            </motion.span>
          )}
        </AnimatePresence>
        <div className="ml-auto flex items-center gap-2">
          {group && group.planCount > 0 && (
            <>
              <Button
                size="sm"
                variant="ghost"
                icon={<Play size={12} aria-hidden />}
                aria-label={t('groups.header.runAllOf', { name })}
                disabled={actions.running || group.enabledPlanCount === 0}
                onClick={() => actions.runAll(group)}
              >
                {t('groups.header.runAll')}
              </Button>
              <Switch checked={allEnabled} onCheckedChange={(v) => actions.setAllEnabled(group, v)} label={t('groups.header.toggleAll', { name })} />
            </>
          )}
          {group && (
            <Menu
              trigger={<IconButton size="sm" label={t('groups.header.menu', { name })} icon={<MoreHorizontal size={15} />} tooltip={false} />}
              items={groupMenuItems(t, group, openDialog, (enabled) => actions.setAllEnabled(group, enabled))}
            />
          )}
        </div>
      </header>
      {!collapsed &&
        (serverCount === 0 ? (
          <p className="mx-2 mt-1 mb-1 grid h-20 place-items-center rounded-[14px] border border-dashed border-border-2 text-xs text-fg-3">
            {group ? t('groups.header.empty') : t('groups.header.emptyDrop')}
          </p>
        ) : (
          <div className="mt-1 grid grid-cols-[repeat(auto-fill,minmax(360px,1fr))] gap-4">{children}</div>
        ))}
    </section>
  );
}
