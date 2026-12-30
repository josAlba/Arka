/**
 * The dialogs and windows mounted once at the root, each one imported on demand.
 *
 * They are rendered only after their store asks for them (and stay mounted afterwards,
 * so closing animations and pending tasks survive). This keeps the initial JS free of
 * the wizards, the data explorer, the file manager and the Git view.
 */
import { Suspense, lazy, useState, type ComponentType, type LazyExoticComponent } from 'react';
import { useCatalogUi } from '@/features/catalog/store';
import { useDestinationsUi } from '@/features/destinations/store';
import { useUnlockUi } from '@/features/destinations/unlock';
import { useExplorerUi } from '@/features/data-explorer/store';
import { useFilesUi } from '@/features/files/store';
import { useGitUi } from '@/features/git/store';
import { useRestoreUi } from '@/features/restore/store';
import { useServerEditor } from '@/features/servers/store';
import { useGroupDialogs } from '@/features/servers/groupDialogs';
import { useOpsDialogs } from '@/features/settings/store/opsDialogs';
import { useTasksUi } from '@/features/tasks/store';

const LostVersionHost = lazy(() => import('@/features/catalog/LostVersionHost').then((m) => ({ default: m.LostVersionHost })));
const RunDetailHost = lazy(() => import('@/features/catalog/RunDetailHost').then((m) => ({ default: m.RunDetailHost })));
const RestoreDetailHost = lazy(() => import('@/features/restore/RestoreDetailHost').then((m) => ({ default: m.RestoreDetailHost })));
const DataExplorerHost = lazy(() => import('@/features/data-explorer/DataExplorerHost').then((m) => ({ default: m.DataExplorerHost })));
const FilesHost = lazy(() => import('@/features/files/FilesHost').then((m) => ({ default: m.FilesHost })));
const GitHost = lazy(() => import('@/features/git/GitHost').then((m) => ({ default: m.GitHost })));
const ServerEditorHost = lazy(() => import('@/features/servers/ServerEditorHost').then((m) => ({ default: m.ServerEditorHost })));
const GroupDialogsHost = lazy(() => import('@/features/servers/components/groups/GroupDialogsHost').then((m) => ({ default: m.GroupDialogsHost })));
const TaskWizardHost = lazy(() => import('@/features/tasks/TaskWizardHost').then((m) => ({ default: m.TaskWizardHost })));
const OpsDialogsHost = lazy(() => import('@/features/settings/components/OpsDialogsHost').then((m) => ({ default: m.OpsDialogsHost })));
const DestinationsHost = lazy(() => import('@/features/destinations/DestinationsHost').then((m) => ({ default: m.DestinationsHost })));

/** Mounts a host the first time it is needed and keeps it from then on. */
function HostGate({ active, component: Component }: { active: boolean; component: LazyExoticComponent<ComponentType> }) {
  const [opened, setOpened] = useState(false);
  // Official "adjust state while rendering" pattern: it stays open after the first request.
  if (active && !opened) setOpened(true);
  if (!opened) return null;
  return (
    <Suspense fallback={null}>
      <Component />
    </Suspense>
  );
}

export function RootHosts() {
  const runId = useCatalogUi((s) => s.runId !== null);
  const lost = useCatalogUi((s) => s.lost !== null);
  const detailId = useRestoreUi((s) => s.detailId !== null);
  const explorerOpen = useExplorerUi((s) => s.prepare !== null || s.explorerId !== null);
  const filesOpen = useFilesUi((s) => s.target !== null || s.transfersOpen);
  const gitOpen = useGitUi((s) => s.repoId !== null);
  const serverEditor = useServerEditor((s) => s.request !== null);
  const groupDialog = useGroupDialogs((s) => s.dialog !== null);
  const taskWizard = useTasksUi((s) => s.wizard !== null);
  const opsDialog = useOpsDialogs((s) => s.exportWith !== undefined || s.importOpen || s.rebuildOpen);
  const unlock = useUnlockUi((s) => s.request !== null);
  const destinations =
    useDestinationsUi((s) => s.detailId !== null || s.wizardOpen || s.transferFrom !== null || s.recoveryOpen) || unlock;

  return (
    <>
      <HostGate active={runId} component={RunDetailHost} />
      <HostGate active={lost} component={LostVersionHost} />
      <HostGate active={detailId} component={RestoreDetailHost} />
      <HostGate active={explorerOpen} component={DataExplorerHost} />
      <HostGate active={filesOpen} component={FilesHost} />
      <HostGate active={gitOpen} component={GitHost} />
      <HostGate active={serverEditor} component={ServerEditorHost} />
      <HostGate active={groupDialog} component={GroupDialogsHost} />
      <HostGate active={taskWizard} component={TaskWizardHost} />
      <HostGate active={opsDialog} component={OpsDialogsHost} />
      <HostGate active={destinations} component={DestinationsHost} />
    </>
  );
}
