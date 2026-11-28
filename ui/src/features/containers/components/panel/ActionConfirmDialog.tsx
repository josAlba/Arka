/**
 * The confirmation of an action on a container (RF-32, SDD §14.8): it names the container
 * and its server; stopping or restarting asks for the container name typed; stopping warns
 * about the backup tasks of its databases. While Docker works (an action waits for a running
 * backup of the same server) it says so instead of looking frozen.
 */
import { Hourglass, TriangleAlert } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog, Field, TextInput } from '@/design-system/primitives';
import type { ContainerAction, ContainerBackupPlanRefDto, ContainerDto } from '@/lib/contracts-containers';
import { useContainerActionMutation } from '@/lib/ipc-containers';
import { useLiveStore } from '@/lib/live-store';
import { useToasts } from '@/shell/toasts';
import { useContainerErrorText } from '../../hooks/useContainerErrorText';
import { useDelayedFlag } from '../../hooks/useDelayedFlag';
import { confirmationMatches, needsTypedName, warnsAboutBackups } from '../../model/actions';
import { ACTION_ICON } from './actionIcons';
import { RichText } from './RichText';

export interface ActionConfirmDialogProps {
  container: ContainerDto;
  serverName: string;
  action: ContainerAction;
  backupPlans: readonly ContainerBackupPlanRefDto[];
  onClose(): void;
}

export function ActionConfirmDialog({ container, serverName, action, backupPlans, onClose }: ActionConfirmDialogProps) {
  const { t } = useTranslation('containers');
  const errorText = useContainerErrorText();
  const toast = useToasts((s) => s.push);
  const run = useContainerActionMutation();
  const [typed, setTyped] = useState('');
  const typedName = needsTypedName(action);
  const confirmed = confirmationMatches(action, typed, container.name);
  const late = useDelayedFlag(run.isPending, 1_500);
  const backupRunning = useLiveStore((s) => Object.values(s.progressByPlan).some((p) => p.serverId === container.serverId));
  const danger = action !== 'start';
  const Icon = ACTION_ICON[action];

  const submit = () => {
    if (!confirmed || run.isPending) return;
    run.mutate(
      { serverId: container.serverId, containerId: container.id, action, confirmation: typedName ? typed.trim() : container.name },
      {
        onSuccess: (result) => {
          const key = result.outcome === 'alreadyInState' ? (`already.${action}` as const) : (`done.${action}` as const);
          toast({ tone: result.outcome === 'alreadyInState' ? 'info' : 'ok', text: t(`actions.${key}`, { name: container.name }) });
          onClose();
        },
      },
    );
  };

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !run.isPending && onClose()}
      size="sm"
      icon={<Icon size={17} className={danger ? 'text-err' : undefined} aria-hidden />}
      title={t(`actions.confirm.title.${action}`, { name: container.name })}
      modalLock={run.isPending}
      footer={
        <>
          <Button variant="ghost" disabled={run.isPending} onClick={onClose} {...(typedName ? {} : { 'data-autofocus': true })}>
            {t('actions.confirm.cancel')}
          </Button>
          <Button variant={danger ? 'dangerSolid' : 'primary'} disabled={!confirmed || run.isPending} onClick={submit} data-testid="container-action-run">
            {run.isPending ? t(`actions.confirm.running.${action}`) : t(`actions.confirm.run.${action}`)}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4 text-sm leading-relaxed text-fg-2" data-testid="container-action-dialog" data-action={action}>
        <p>
          <RichText text={t(`actions.confirm.body.${action}`, { name: container.name, server: serverName })} />
        </p>
        {warnsAboutBackups(action, backupPlans) && (
          <div className="flex gap-2.5 rounded-md border border-[var(--line-warn)] bg-tint-warn px-3 py-2.5 text-fg-1" data-testid="container-stop-backups">
            <TriangleAlert size={16} className="mt-0.5 shrink-0 text-warn" aria-hidden />
            <p>
              <RichText
                text={t('actions.confirm.backups', { count: backupPlans.length, plans: backupPlans.map((p) => p.name).join(', ') })}
              />
            </p>
          </div>
        )}
        {typedName && (
          <Field label={<RichText text={t('actions.confirm.typeName', { name: container.name })} />}>
            {({ id, describedBy }) => (
              <TextInput
                id={id}
                aria-describedby={describedBy}
                aria-label={t('actions.confirm.typeNameLabel')}
                mono
                autoFocus
                autoComplete="off"
                spellCheck={false}
                value={typed}
                placeholder={container.name}
                disabled={run.isPending}
                onChange={(e) => setTyped(e.target.value)}
                onKeyDown={(e) => e.key === 'Enter' && submit()}
              />
            )}
          </Field>
        )}
        {late && (
          <p className="flex items-center gap-2 text-fg-2" role="status" data-testid="container-action-waiting">
            <Hourglass size={14} className="shrink-0 text-fg-3" aria-hidden />
            {backupRunning ? t('actions.confirm.waitingBackup', { server: serverName }) : t('actions.confirm.waitingSlow')}
          </p>
        )}
        {run.isError && (
          <p className="flex items-start gap-2 text-err" role="alert">
            <TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden />
            {t('actions.confirm.failed', { reason: errorText(run.error) })}
          </p>
        )}
      </div>
    </Dialog>
  );
}
