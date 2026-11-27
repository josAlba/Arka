/** Group actions with their toasts: copy all now, enable/pause all, move a server. */
import { useTranslation } from 'react-i18next';
import { errorText } from '@/lib/errors';
import type { ServerGroupDto } from '@/lib/contracts';
import { useMoveServerToGroup, useRunServerGroupNow, useSetServerGroupPlansEnabled } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';

export function useGroupActions() {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const run = useRunServerGroupNow();
  const setEnabled = useSetServerGroupPlansEnabled();
  const move = useMoveServerToGroup();
  const failed = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });

  return {
    runAll: (group: ServerGroupDto) =>
      run.mutate(group.id, {
        onSuccess: (r) => {
          toast({ tone: r.queued > 0 ? 'ok' : 'info', text: t('groups.toast.ran', { count: r.queued, name: group.name }) });
          if (r.alreadyRunning + r.offline > 0) {
            toast({ tone: 'warn', text: t('groups.toast.skipped', { running: r.alreadyRunning, offline: r.offline }) });
          }
        },
        onError: failed,
      }),
    setAllEnabled: (group: ServerGroupDto, enabled: boolean) =>
      setEnabled.mutate(
        { groupId: group.id, enabled },
        {
          onSuccess: () => toast({ tone: 'ok', text: t(enabled ? 'groups.toast.enabled' : 'groups.toast.disabled', { name: group.name }) }),
          onError: failed,
        },
      ),
    moveServer: (server: { id: string; name: string }, groupId: string | null, groupName: string) =>
      move.mutate(
        { serverId: server.id, groupId },
        {
          onSuccess: () => toast({ tone: 'ok', text: t('groups.toast.moved', { server: server.name, group: groupName }) }),
          onError: failed,
        },
      ),
    running: run.isPending,
  };
}
