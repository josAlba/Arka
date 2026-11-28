/**
 * Moves a container (or a compose project) to a group and tells the user, with the warning
 * of SDD §6.9 when an earlier pattern keeps it ("… tiene prioridad · Subir el grupo").
 */
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import type { ContainerMapDto, ContainerTargetDto } from '@/lib/contracts-containers';
import { errorText } from '@/lib/errors';
import { containerKeys, useMoveContainerToGroup, useReorderContainerGroups } from '@/lib/ipc-containers';
import { useToasts } from '@/shell/toasts';

export function useMoveContainer() {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  const queryClient = useQueryClient();
  const move = useMoveContainerToGroup();
  const reorder = useReorderContainerGroups();
  const toast = useToasts((s) => s.push);
  return (target: ContainerTargetDto, groupId: string | null, name: string, groupName: string | null) =>
    move.mutate(
      { target, groupId },
      {
        onSuccess: (outcome) => {
          const shadow = outcome.shadowedBy;
          if (shadow && groupId) {
            toast({
              tone: 'warn',
              text: t('groups.shadowed', { pattern: shadow.pattern, group: shadow.groupName }),
              action: {
                label: t('groups.raise'),
                run: () => {
                  const map = queryClient.getQueryData<ContainerMapDto>(containerKeys.map);
                  if (!map) return;
                  const order = [...map.groups].sort((a, b) => a.position - b.position).map((g) => g.id);
                  const at = order.indexOf(shadow.groupId);
                  const rest = order.filter((id) => id !== groupId);
                  rest.splice(Math.max(0, at), 0, groupId);
                  reorder.mutate(rest);
                },
              },
            });
            return;
          }
          toast({ tone: 'ok', text: groupName ? t('groups.moved', { name, group: groupName }) : t('groups.movedOut', { name }) });
        },
        onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, e) }) }),
      },
    );
}
