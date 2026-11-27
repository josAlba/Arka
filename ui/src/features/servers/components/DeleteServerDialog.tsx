/** Delete a server — blocked (with a way to its tasks) while it still has tasks. */
import { ListTodo, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Button, ConfirmDialog, Dialog } from '@/design-system/primitives';
import { useTasksUi } from '@/features/tasks/store';
import type { ServerDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { usePlans, useRemoveServer } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';

export function DeleteServerDialog({ server, onClose }: { server: ServerDto | null; onClose: () => void }) {
  const { t } = useTranslation();
  const plans = usePlans();
  const remove = useRemoveServer();
  const toast = useToasts((s) => s.push);
  const setServerFilter = useTasksUi((s) => s.setServerFilter);
  const blocked = (server?.planIds.length ?? 0) > 0;
  const names = plans.data?.filter((p) => p.serverId === server?.id).map((p) => p.name) ?? [];

  if (server && blocked) {
    return (
      <Dialog
        open
        onOpenChange={(o) => !o && onClose()}
        size="sm"
        icon={<ListTodo size={18} />}
        title={t('servers.delete.blockedTitle', { name: server.name })}
        description={t('servers.delete.blockedBody', { count: server.planIds.length })}
        footer={
          <>
            <Button variant="ghost" onClick={onClose}>
              {t('common.close')}
            </Button>
            <Button
              variant="primary"
              onClick={() => {
                setServerFilter(server.id);
                onClose();
                navigate('tasks');
              }}
            >
              {t('servers.delete.viewTasks')}
            </Button>
          </>
        }
      >
        <ul className="flex flex-col gap-1">
          {names.map((n) => (
            <li key={n} className="flex items-center gap-2 rounded-sm bg-bg-2 px-3 py-2 text-sm text-fg-1">
              <ListTodo size={13} className="text-fg-3" aria-hidden />
              {n}
            </li>
          ))}
        </ul>
      </Dialog>
    );
  }

  return (
    <ConfirmDialog
      open={server !== null}
      onOpenChange={(o) => !o && onClose()}
      icon={<Trash2 size={18} />}
      title={t('servers.delete.title', { name: server?.name ?? '' })}
      confirmLabel={t('servers.delete.confirm')}
      pending={remove.isPending}
      onConfirm={() => {
        if (!server) return;
        remove.mutate(server.id, {
          onSuccess: () => {
            toast({ tone: 'ok', text: t('servers.delete.deleted', { name: server.name }) });
            onClose();
          },
          onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
        });
      }}
    >
      {t('servers.delete.body')}
    </ConfirmDialog>
  );
}
