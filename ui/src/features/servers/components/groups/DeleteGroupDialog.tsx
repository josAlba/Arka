/** Deleting a group never deletes servers: they go to "Sin grupo". */
import { FolderX } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { ConfirmDialog } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';
import type { ServerGroupDto } from '@/lib/contracts';
import { useDeleteServerGroup } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';

export function DeleteGroupDialog({ group, open, onClose }: { group: ServerGroupDto; open: boolean; onClose: () => void }) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const remove = useDeleteServerGroup();
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('groups.delete.title', { name: group.name })}
      icon={<FolderX size={17} />}
      confirmLabel={t('groups.delete.confirm')}
      pending={remove.isPending}
      onConfirm={() =>
        remove.mutate(group.id, {
          onSuccess: () => {
            toast({ tone: 'ok', text: t('groups.toast.deleted', { name: group.name }) });
            onClose();
          },
          onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
        })
      }
    >
      {t('groups.delete.body', { count: group.serverCount })}
    </ConfirmDialog>
  );
}
