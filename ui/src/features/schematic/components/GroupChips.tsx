/**
 * Chips of the server groups above the canvas (SDD §14.3): show only some groups. A view
 * filter — no data changes. Also the way into group management.
 */
import { Eye, FolderPlus, Settings2 } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { GroupDot } from '@/features/servers/components/groups/GroupDot';
import { chipColors } from '@/features/servers/components/groups/chipColors';
import { useGroupDialogs } from '@/features/servers/groupDialogs';
import { UNGROUPED, type SchematicDto } from '@/lib/contracts';
import { useSchematicUi } from '../store';

export function GroupChips({ dto }: { dto: SchematicDto }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const { theme } = useTheme();
  const hidden = useSchematicUi((s) => s.hiddenGroups);
  const toggle = useSchematicUi((s) => s.toggleGroupHidden);
  const showAll = useSchematicUi((s) => s.showAllGroups);
  const openDialog = useGroupDialogs((s) => s.open);
  const groups = [...(dto.groups ?? [])].sort((a, b) => a.position - b.position);
  if (groups.length === 0) return null;
  const known = new Set(groups.map((g) => g.id));
  const ungrouped = dto.servers.filter((s) => !known.has(s.groupId ?? '')).length;
  const chips = [
    ...groups.map((g) => ({ key: g.id, name: g.name, identity: g.identity, count: g.serverCount })),
    { key: UNGROUPED, name: t('groups.ungrouped'), identity: null, count: ungrouped },
  ];
  const hiddenCount = chips.filter((c) => hidden[c.key]).length;

  return (
    <motion.div
      role="toolbar"
      aria-label={t('groups.filter.label')}
      initial={{ opacity: 0, y: reduced ? 0 : -4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : quick}
      className="glass pointer-events-auto absolute top-3 left-4 z-10 flex max-w-[calc(100%-300px)] items-center gap-1 overflow-x-auto rounded-md border border-border-1 p-1 shadow-float"
    >
      <button
        type="button"
        aria-pressed={hiddenCount === 0}
        onClick={showAll}
        className={cx(
          'flex h-8 shrink-0 items-center gap-1.5 rounded-sm px-2.5 text-xs font-medium transition-colors',
          hiddenCount === 0 ? 'bg-[var(--signal)]/10 text-[var(--signal)]' : 'text-fg-2 hover:bg-hover hover:text-fg-1',
        )}
        title={t('groups.filter.showAll')}
      >
        <Eye size={13} aria-hidden />
        {t('groups.all')}
      </button>
      <span className="mx-0.5 h-4 w-px shrink-0 bg-border-2" aria-hidden />
      {chips.map((c) => {
        const on = !hidden[c.key];
        return (
          <button
            key={c.key}
            type="button"
            aria-pressed={on}
            aria-label={t(on ? 'groups.filter.hide' : 'groups.filter.show', { name: c.name })}
            onClick={() => toggle(c.key)}
            className={cx(
              'flex h-8 shrink-0 items-center gap-1.5 rounded-sm border px-2.5 text-xs font-medium transition-[background-color,color,border-color,opacity]',
              on ? 'text-fg-1' : 'border-transparent text-fg-3 opacity-70 hover:opacity-100',
            )}
            style={on ? (c.identity ? chipColors(c.identity, theme, 'soft') : { borderColor: 'var(--border-2)', background: 'var(--surface-hover)' }) : undefined}
          >
            <GroupDot identity={c.identity} size={16} icon />
            <span className={on ? undefined : 'line-through decoration-fg-3/60'}>{c.name}</span>
            <span className="num text-fg-3">{c.count}</span>
          </button>
        );
      })}
      <span className="mx-0.5 h-4 w-px shrink-0 bg-border-2" aria-hidden />
      <IconButton size="sm" label={t('groups.actions.create')} icon={<FolderPlus size={14} />} onClick={() => openDialog({ kind: 'manage', create: true })} />
      <IconButton size="sm" label={t('groups.actions.manage')} icon={<Settings2 size={14} />} onClick={() => openDialog({ kind: 'manage' })} />
    </motion.div>
  );
}
