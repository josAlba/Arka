/** Task wizard (create / edit), mounted once at the root and opened through `useTasksUi`. */
import { AnimatePresence } from 'motion/react';
import { usePlans, useServers } from '@/lib/ipc';
import { initialDraft, draftFromFolder, draftFromPlan } from './model/draft';
import { TaskWizard } from './components/wizard/TaskWizard';
import { useTasksUi } from './store';

export function TaskWizardHost() {
  const request = useTasksUi((s) => s.wizard);
  const close = useTasksUi((s) => s.closeWizard);
  const plans = usePlans();
  const servers = useServers();
  const ready = request !== null && plans.data !== undefined && servers.data !== undefined;
  const plan = request?.mode === 'edit' ? plans.data?.find((p) => p.id === request.planId) : undefined;
  const show = ready && (request.mode === 'create' || plan !== undefined);

  return (
    <AnimatePresence>
      {show && plans.data && servers.data && (
        <TaskWizard
          key={request.mode === 'edit' ? `edit-${request.planId}` : 'create'}
          initial={
            plan
              ? draftFromPlan(plan)
              : request.mode === 'create' && request.folder
                ? draftFromFolder(request.serverId ?? null, request.folder)
                : request.mode === 'create' && request.database
                  ? { ...initialDraft(request.serverId ?? null), database: request.database }
                  : initialDraft(request.mode === 'create' ? (request.serverId ?? null) : null)
          }
          initialStep={plan ? 'schedule' : request.mode === 'create' && request.serverId ? 'resource' : 'server'}
          servers={servers.data}
          plans={plans.data}
          {...(plan ? { plan } : {})}
          onClose={close}
        />
      )}
    </AnimatePresence>
  );
}
