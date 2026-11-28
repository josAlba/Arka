/**
 * "Abrir terminal" in the server panel of the schematic (SDD §14.11): disabled with its reason
 * when the server cannot open one. The side panel stays: the terminal opens below it.
 */
import { SquareTerminal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { ServerPanelAction, type ServerPanelSlotProps } from '@/features/schematic/components/panel/server/slotKit';
import { useTerminalAvailability } from '../hooks/useTerminalTargets';
import { reasonKey } from '../model/availability';
import { openTerminal } from '../session';

export function OpenTerminalAction({ ctx }: ServerPanelSlotProps) {
  const { t } = useTranslation('terminal');
  const reason = reasonKey(useTerminalAvailability(ctx.serverId));
  return (
    <ServerPanelAction
      icon={<SquareTerminal size={14} />}
      label={t('open')}
      disabledReason={reason ? t(reason) : null}
      onClick={() => openTerminal({ serverId: ctx.serverId, serverName: ctx.node.name })}
    />
  );
}
