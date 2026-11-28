/** Menu items of a group: rename, colour, enable/pause all, export and delete. */
import { FileUp, Palette, PauseCircle, PencilLine, PlayCircle, Trash2 } from 'lucide-react';
import { useOpsDialogs } from '@/features/settings/store/opsDialogs';
import type { TFunction } from 'i18next';
import type { MenuItem } from '@/design-system/primitives';
import type { ServerGroupDto } from '@/lib/contracts';
import type { GroupDialog } from '../../groupDialogs';

export function groupMenuItems(
  t: TFunction,
  group: ServerGroupDto,
  open: (dialog: GroupDialog) => void,
  setAllEnabled?: (enabled: boolean) => void,
): MenuItem[] {
  const items: MenuItem[] = [
    { key: 'rename', label: t('groups.actions.rename'), icon: <PencilLine size={14} />, onSelect: () => open({ kind: 'edit', groupId: group.id, focus: 'name' }) },
    { key: 'color', label: t('groups.actions.color'), icon: <Palette size={14} />, onSelect: () => open({ kind: 'edit', groupId: group.id, focus: 'color' }) },
  ];
  if (setAllEnabled && group.planCount > 0) {
    items.push(
      group.enabledPlanCount === group.planCount
        ? { key: 'disable', label: t('groups.actions.disableAll'), icon: <PauseCircle size={14} />, onSelect: () => setAllEnabled(false), separatorBefore: true }
        : { key: 'enable', label: t('groups.actions.enableAll'), icon: <PlayCircle size={14} />, onSelect: () => setAllEnabled(true), separatorBefore: true },
    );
  }
  items.push({
    key: 'export',
    label: t('ops.menu.exportGroup'),
    icon: <FileUp size={14} />,
    onSelect: () => useOpsDialogs.getState().openExport({ groupIds: [group.id] }),
    separatorBefore: true,
  });
  items.push({
    key: 'delete',
    label: t('groups.actions.delete'),
    icon: <Trash2 size={14} />,
    onSelect: () => open({ kind: 'delete', groupId: group.id }),
    danger: true,
    separatorBefore: true,
  });
  return items;
}
