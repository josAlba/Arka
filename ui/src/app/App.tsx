import { CopyNowGuard } from '@/features/daily/components/CopyNowGuard';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { AnimatePresence, MotionConfig, motion } from 'motion/react';
import { Suspense, lazy, useEffect, useState, type ComponentType } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Skeleton, TooltipProvider } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { useBackendEvents } from '@/lib/ipc';
import { useDestinationEvents } from '@/lib/ipc-destinations';
import { startVisibilityWatcher } from '@/lib/visibility';
import { useAppNotifications } from '@/shell/useAppNotifications';
import { CommandPaletteHost } from '@/shell/CommandPaletteHost';
import { KpiBar } from '@/shell/KpiBar';
import { RunDock } from '@/shell/RunDock';
import { TerminalPanelHost } from '@/features/terminal/TerminalPanelHost';
import { Toaster } from '@/shell/Toaster';
import { TopBar } from '@/shell/TopBar';
import { useRoute, type Route } from './router';
import { RootHosts } from './hosts';
// The schematic is the default route: eager so its first paint has no async fallback.
import SchematicScreen from '@/features/schematic';

const CatalogScreen = lazy(() => import('@/features/catalog'));
const ContainersScreen = lazy(() => import('@/features/containers'));
const GitScreen = lazy(() => import('@/features/git/screen/GitScreen'));
const DatabasesScreen = lazy(() => import('@/features/databases/screen/DatabasesScreen'));
const RestoreScreen = lazy(() => import('@/features/restore'));
const ServersScreen = lazy(() => import('@/features/servers'));
const SettingsScreen = lazy(() => import('@/features/settings'));
const TasksScreen = lazy(() => import('@/features/tasks'));
const AlertsScreen = lazy(() => import('@/features/alerts'));
const DestinationsScreen = lazy(() => import('@/features/destinations'));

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

const TaskDetail = lazy(() => import('@/features/tasks/detail/TaskDetail'));
const ServerDetail = lazy(() => import('@/features/servers/detail/ServerDetail'));
const DatabaseDetail = lazy(() => import('@/features/databases/detail/DatabaseDetail'));

/** Detail views of a screen (`#/tasks/<id>`, SDD §14.4). */
const DETAIL_SCREENS: Partial<Record<Route, ComponentType<{ id: string }>>> = {
  tasks: ({ id }) => <TaskDetail planId={id} />,
  servers: ({ id }) => <ServerDetail serverId={id} />,
  databases: ({ id }) => <DatabaseDetail param={id} />,
};

/** Fixed-size skeleton while a screen chunk arrives (no layout shift under the top bar). */
function ScreenFallback() {
  const { t } = useTranslation();
  return (
    <div className="flex h-full flex-col gap-3 p-6" role="status" aria-label={t('common.loading')}>
      <Skeleton className="h-8 w-48" />
      <Skeleton className="h-4 w-72" />
      <Skeleton className="mt-2 h-64 w-full" />
    </div>
  );
}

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
              <Suspense fallback={<ScreenFallback />}>
                {Detail && param ? <Detail id={param} /> : <Screen />}
              </Suspense>
            </motion.div>
          </AnimatePresence>
        </main>
        {/* The terminal (SDD §14.11): in the flow, under the screen; the dock floats above it. */}
        <TerminalPanelHost />
        <RunDock />
        <CommandPaletteHost />
        <RootHosts />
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
  // Hidden window: pause react-query and the live progress rendering (SDD §14.7).
  useEffect(() => startVisibilityWatcher(), []);
  return (
    <QueryClientProvider client={queryClient}>
      <TooltipProvider delayDuration={350}>
        <Root />
      </TooltipProvider>
    </QueryClientProvider>
  );
}
