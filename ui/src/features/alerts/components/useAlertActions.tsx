/**
 * The actions of an alert, by kind (SDD §14.14): Ver, Copiar ahora (a failed copy),
 * Comprobar espacio (low space), Confirmar huella (a changed host key) and Resolver (open
 * ones). Acting on an alert marks it read.
 */
import { CheckCheck, ExternalLink, HardDrive, Play, ShieldCheck } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useServerEditor } from '@/features/servers/store';
import type { AlertDto } from '@/lib/contracts-alerts';
import { errorText } from '@/lib/errors';
import { useRunPlanNow } from '@/lib/ipc';
import { useCheckSpaceNow, useMarkAlertsRead, useResolveAlert } from '@/lib/ipc-alerts';
import { useToasts } from '@/shell/toasts';
import { openAlertSubject } from '../entry';

export interface AlertAction {
  id: 'view' | 'retry' | 'checkSpace' | 'confirmKey' | 'resolve';
  label: string;
  icon: ReactNode;
  run: () => void;
  pending?: boolean;
}

export function useAlertActions(alert: AlertDto): AlertAction[] {
  const { t } = useTranslation('alerts');
  const { t: tApp } = useTranslation();
  const toast = useToasts((s) => s.push);
  const markRead = useMarkAlertsRead();
  const resolve = useResolveAlert();
  const runNow = useRunPlanNow();
  const check = useCheckSpaceNow();
  const openEditor = useServerEditor((s) => s.openEdit);
  const read = () => {
    if (!alert.read) markRead.mutate([alert.id]);
  };
  const failed = (e: unknown) => toast({ tone: 'err', text: t('actions.failed', { message: errorText(tApp, e) }) });
  const out: AlertAction[] = [
    {
      id: 'view',
      label: t('actions.view'),
      icon: <ExternalLink size={13} aria-hidden />,
      run: () => {
        read();
        openAlertSubject(alert);
      },
    },
  ];
  const open = alert.state === 'open';
  if (open && alert.kind === 'runFailed' && alert.planId) {
    const planId = alert.planId;
    out.push({
      id: 'retry',
      label: t('actions.retry'),
      icon: <Play size={13} aria-hidden />,
      pending: runNow.isPending,
      run: () => {
        read();
        runNow.mutate(planId, {
          onSuccess: () => toast({ tone: 'ok', text: t('actions.started', { plan: alert.params.planName ?? '' }) }),
          onError: failed,
        });
      },
    });
  }
  if (open && alert.kind === 'lowSpace') {
    const subject = alert.serverId ? { kind: 'server' as const, id: alert.serverId } : { kind: 'thisMac' as const, id: 'this-mac' };
    out.push({
      id: 'checkSpace',
      label: t('actions.checkSpace'),
      icon: <HardDrive size={13} aria-hidden />,
      pending: check.isPending,
      run: () => {
        read();
        check.mutate(subject, { onSuccess: () => toast({ tone: 'info', text: t('space.checked') }), onError: failed });
      },
    });
  }
  if (open && alert.kind === 'hostKeyChanged' && alert.serverId) {
    const serverId = alert.serverId;
    out.push({
      id: 'confirmKey',
      label: t('actions.confirmKey'),
      icon: <ShieldCheck size={13} aria-hidden />,
      run: () => {
        read();
        openEditor(serverId);
      },
    });
  }
  if (open) {
    out.push({
      id: 'resolve',
      label: t('actions.resolve'),
      icon: <CheckCheck size={13} aria-hidden />,
      pending: resolve.isPending,
      run: () => resolve.mutate(alert.id, { onSuccess: () => toast({ tone: 'ok', text: t('actions.resolved') }), onError: failed }),
    });
  }
  return out;
}
