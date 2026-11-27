/**
 * The actions of a container (RF-32): restart, stop or start (only those that make sense
 * in its state) and "Ver logs". With monitoring off or paused they are disabled with the
 * reason. Each one opens its confirmation; nothing runs from a single click.
 */
import { ScrollText } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import type { ContainerAction, ContainerBackupPlanRefDto, ContainerDto } from '@/lib/contracts-containers';
import { actionsFor } from '../../model/actions';
import { ActionConfirmDialog } from './ActionConfirmDialog';
import { ACTION_ICON } from './actionIcons';
import { LogsDialog } from './LogsDialog';
import { Section } from './Section';

export interface ActionsSectionProps {
  container: ContainerDto;
  serverName: string;
  available: boolean;
  paused: boolean;
  backupPlans: readonly ContainerBackupPlanRefDto[];
}

export function ActionsSection({ container, serverName, available, paused, backupPlans }: ActionsSectionProps) {
  const { t } = useTranslation('containers');
  const [confirming, setConfirming] = useState<ContainerAction | null>(null);
  const [logs, setLogs] = useState(false);
  const actions = actionsFor(container.state);
  const reason = available ? null : paused ? t('actions.unavailablePaused') : t('actions.unavailable');

  return (
    <Section title={t('actions.title')} testId="container-actions">
      <div className="flex flex-wrap items-center gap-2">
        {actions.map((action) => {
          const Icon = ACTION_ICON[action];
          return (
            <Button
              key={action}
              size="sm"
              variant={action === 'start' ? 'secondary' : 'danger'}
              icon={<Icon size={13} aria-hidden />}
              disabled={!available}
              onClick={() => setConfirming(action)}
              data-testid={`container-action-${action}`}
            >
              {t(`actions.${action}`)}
            </Button>
          );
        })}
        <Button size="sm" icon={<ScrollText size={13} aria-hidden />} disabled={!available} onClick={() => setLogs(true)} data-testid="container-action-logs">
          {t('actions.logs')}
        </Button>
      </div>
      {reason ? (
        <p className="text-xs leading-relaxed text-fg-3" data-testid="container-actions-reason">
          {reason}
        </p>
      ) : actions.length === 0 ? (
        <p className="text-xs leading-relaxed text-fg-3">{t('actions.noneForState', { state: t(`state.${container.state}`) })}</p>
      ) : (
        <p className="text-xs leading-relaxed text-fg-3">{t('actions.hint')}</p>
      )}
      {confirming && (
        <ActionConfirmDialog container={container} serverName={serverName} action={confirming} backupPlans={backupPlans} onClose={() => setConfirming(null)} />
      )}
      {logs && <LogsDialog container={container} serverName={serverName} onClose={() => setLogs(false)} />}
    </Section>
  );
}
