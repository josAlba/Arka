/** Commands of a task row/card (copy now, cancel, pause, duplicate, delete, log), with toasts. */
import { guardRunNow } from '@/features/daily/copyGuard';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { useCatalogUi } from '@/features/catalog/store';
import type { PlanDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useCancelRun, useDeletePlan, useDuplicatePlan, useRunPlanNow, useSetPlanEnabled } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { useTasksUi } from '../store';

export function useTaskActions() {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const run = useRunPlanNow();
  const cancel = useCancelRun();
  const setEnabled = useSetPlanEnabled();
  const duplicate = useDuplicatePlan();
  const remove = useDeletePlan();
  const openEdit = useTasksUi((s) => s.openEdit);
  const showPlanLog = useCatalogUi((s) => s.showPlanLog);
  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });

  // One hook serves every row: `mutate` callbacks would only fire for the LAST call,
  // so each command reports its own outcome through its promise.
  return {
    runNow: (plan: PlanDto) => void guardRunNow(plan.id, plan.name, () => void run.mutateAsync(plan.id).catch(fail)),
    cancel: (plan: PlanDto) => plan.activeRunId && void cancel.mutateAsync(plan.activeRunId).catch(fail),
    toggle: (plan: PlanDto, enabled: boolean) =>
      void setEnabled.mutateAsync({ planId: plan.id, enabled }).then(
        () => toast({ tone: enabled ? 'ok' : 'neutral', text: t(enabled ? 'tasks.toast.enabled' : 'tasks.toast.disabled', { name: plan.name }) }),
        fail,
      ),
    edit: (plan: PlanDto) => openEdit(plan.id),
    duplicate: (plan: PlanDto) =>
      void duplicate.mutateAsync(plan.id).then(() => toast({ tone: 'info', text: t('tasks.toast.duplicated') }), fail),
    viewLog: (plan: PlanDto) => {
      showPlanLog(plan.id);
      navigate('catalog');
    },
    remove: (plan: PlanDto, done: () => void) =>
      void remove.mutateAsync(plan.id).then(
        () => {
          toast({ tone: 'neutral', text: t('tasks.toast.deleted', { name: plan.name }) });
          done();
        },
        (e: unknown) => {
          fail(e);
          done();
        },
      ),
    removing: remove.isPending,
    runPending: run.isPending,
  };
}
