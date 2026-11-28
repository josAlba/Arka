import { CopyNowGuard } from '@/features/daily/components/CopyNowGuard';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { AnimatePresence, MotionConfig, motion } from 'motion/react';
import { useEffect, useState, type ComponentType } from 'react';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { TooltipProvider } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import CatalogScreen from '@/features/catalog';
import ContainersScreen from '@/features/containers';
import GitScreen from '@/features/git/screen/GitScreen';
import DatabasesScreen from '@/features/databases/screen/DatabasesScreen';
import DatabaseDetail from '@/features/databases/detail/DatabaseDetail';
import SchematicScreen from '@/features/schematic';
import RestoreScreen from '@/features/restore';
import ServersScreen from '@/features/servers';
import SettingsScreen from '@/features/settings';
import TasksScreen from '@/features/tasks';
import AlertsScreen from '@/features/alerts';
import DestinationsScreen from '@/features/destinations';
import { DestinationsHost } from '@/features/destinations/DestinationsHost';
import { RunDetailHost } from '@/features/catalog/RunDetailHost';
import { RestoreDetailHost } from '@/features/restore/RestoreDetailHost';
import { DataExplorerHost } from '@/features/data-explorer/DataExplorerHost';
import { FilesHost } from '@/features/files/FilesHost';
import { GitHost } from '@/features/git/GitHost';
import { ServerEditorHost } from '@/features/servers/ServerEditorHost';
import { GroupDialogsHost } from '@/features/servers/components/groups/GroupDialogsHost';
import { TaskWizardHost } from '@/features/tasks/TaskWizardHost';
import { getBackend, useBackendEvents } from '@/lib/ipc';
import { useDestinationEvents } from '@/lib/ipc-destinations';
import { OpsDialogsHost } from '@/features/settings/components/OpsDialogsHost';
import { useAppNotifications } from '@/shell/useAppNotifications';
import { CommandPalette } from '@/shell/CommandPalette';
import { KpiBar } from '@/shell/KpiBar';
import { RunDock } from '@/shell/RunDock';
import { TerminalPanel } from '@/features/terminal/entry';
import { Toaster } from '@/shell/Toaster';
import { TopBar } from '@/shell/TopBar';
import { useRoute, type Route } from './router';
import TaskDetail from '@/features/tasks/detail/TaskDetail';
import ServerDetail from '@/features/servers/detail/ServerDetail';

const SCREENS: Record<Route, ComponentType> = {
  schematic: SchematicScreen,
  containers: ContainersScreen,
  git: GitScreen,
  databases: DatabasesScreen,
  tasks: TasksScreen,
  catalog: CatalogScreen,
  servers: ServersScreen,
  destinations: DestinationsScreen,
  restore: RestoreScreen,
  settings: SettingsScreen,
  notifications: AlertsScreen,
};

/** Detail views of a screen (`#/tasks/<id>`, SDD §14.4). */
const DETAIL_SCREENS: Partial<Record<Route, ComponentType<{ id: string }>>> = {
  tasks: ({ id }) => <TaskDetail planId={id} />,
  servers: ({ id }) => <ServerDetail serverId={id} />,
  databases: ({ id }) => <DatabaseDetail param={id} />,
};

function Root() {
  useBackendEvents();
  useDestinationEvents();
  useAppNotifications();
  const { theme } = useTheme();
  const { reduced } = useMotionPreference();
  const route = useRoute((s) => s.route);
  const param = useRoute((s) => s.param);
  const Detail = param ? DETAIL_SCREENS[route] : undefined;
  const Screen = SCREENS[route];

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);
  useEffect(() => {
    document.documentElement.dataset.motion = reduced ? 'reduced' : 'full';
    // The wave of the tray icon follows "Movimiento reducido" too (SDD §14.15).
    void getBackend()
      .setTrayReducedMotion(reduced)
      .catch(() => undefined);
  }, [reduced]);

  return (
    <MotionConfig reducedMotion={reduced ? 'always' : 'never'}>
      <div className="flex h-full flex-col">
        <TopBar />
        {/* The KPI strip belongs to the schematic; the other screens summarise in their header. */}
        <AnimatePresence initial={false}>
          {route === 'schematic' && (
            <motion.div
              key="kpi"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : smooth}
            >
              <KpiBar />
            </motion.div>
          )}
        </AnimatePresence>
        <main className="relative min-h-0 flex-1">
          <AnimatePresence mode="wait" initial={false}>
            <motion.div
              key={Detail ? `${route}/${param}` : route}
              className="absolute inset-0"
              initial={{ opacity: 0, y: reduced ? 0 : 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : smooth}
            >
              {Detail && param ? <Detail id={param} /> : <Screen />}
            </motion.div>
          </AnimatePresence>
        </main>
        {/* The terminal (SDD §14.11): in the flow, under the screen; the dock floats above it. */}
        <TerminalPanel />
        <RunDock />
        <CommandPalette />
        <TaskWizardHost />
        <ServerEditorHost />
        <GroupDialogsHost />
        <RunDetailHost />
        <RestoreDetailHost />
        <DataExplorerHost />
        <FilesHost />
        <GitHost />
        <OpsDialogsHost />
        <DestinationsHost />
        <Toaster />
        <CopyNowGuard />
      </div>
    </MotionConfig>
  );
}

export function App() {
  const [queryClient] = useState(
    () => new QueryClient({ defaultOptions: { queries: { retry: 1, refetchOnWindowFocus: false } } }),
  );
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={350}>
        <Root />
      </TooltipProvider>
    </QueryClientProvider>
  );
}
