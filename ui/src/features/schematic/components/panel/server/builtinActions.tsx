/** Actions of the server panel that belong to the schematic itself. */
import { History } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { restoreServer } from '@/features/restore/entry';
import { ServerPanelAction, type ServerPanelSlotProps } from './slotKit';

/** "Restaurar servidor a un momento…": the restore wizard with every resource of the server. */
export function RestoreServerAction({ ctx }: ServerPanelSlotProps) {
  const { t } = useTranslation();
  const hasVersions = ctx.resources.some((r) => r.versionsKept > 0);
  return (
    <ServerPanelAction
      icon={<History size={14} />}
      label={t('serverPanel.restore')}
      disabledReason={ctx.resources.length === 0 ? t('serverPanel.restoreNoTasks') : hasVersions ? null : t('serverPanel.restoreNoVersions')}
      onClick={() => {
        ctx.close();
        restoreServer(ctx.serverId);
      }}
    />
  );
}
