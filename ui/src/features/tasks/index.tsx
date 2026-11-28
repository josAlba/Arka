/** Tasks screen (SDD §14.4): every task with state, schedule, retention, last/next copy and actions. */
import { CalendarDays, FolderTree, LayoutGrid, ListPlus, Rows3, Search, Server, Trash2, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Button, ConfirmDialog, Segmented, Skeleton, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { StateIcon } from '@/features/schematic/components/StateIcon';
import { UNGROUPED, type PlanDto } from '@/lib/contracts';
import { usePlans, useServerGroups, useServers } from '@/lib/ipc';
import { cx } from '@/design-system/cx';
import { GroupDot } from '@/features/servers/components/groups/GroupDot';
import { GroupFilterChips } from '@/features/servers/components/groups/GroupFilterChips';
import { LoadError } from '@/shell/LoadError';
import { Screen } from '@/shell/Screen';
import { TaskCards } from './components/TaskCards';
import { TaskTable } from './components/TaskTable';
import { useTaskActions } from './hooks/useTaskActions';
import { countByState, filterPlans, groupPlans, matchesStateFilter } from './model/list';
import { useTasksUi } from './store';
import { CalendarView } from './calendar/CalendarView';

type View = 'table' | 'cards' | 'calendar';
const VIEW_KEY = 'arka.tasks.view';

function readView(): View {
  try {
    const stored = globalThis.localStorage?.getItem(VIEW_KEY);
    return stored === 'cards' || stored === 'calendar' ? stored : 'table';
  } catch {
    return 'table';
  }
}

export default function TasksScreen() {
  const { t } = useTranslation();
  const { t: tDaily } = useTranslation('daily');
  const { reduced } = useMotionPreference();
  const plans = usePlans();
  const servers = useServers();
  const serverFilter = useTasksUi((s) => s.serverFilter);
  const setServerFilter = useTasksUi((s) => s.setServerFilter);
  const stateFilter = useTasksUi((s) => s.stateFilter);
  const setStateFilter = useTasksUi((s) => s.setStateFilter);
  const groupFilter = useTasksUi((s) => s.groupFilter);
  const setGroupFilter = useTasksUi((s) => s.setGroupFilter);
  const groupBy = useTasksUi((s) => s.groupBy);
  const setGroupBy = useTasksUi((s) => s.setGroupBy);
  const groups = useServerGroups();
  const hasGroups = (groups.data?.length ?? 0) > 0;
  const openCreate = useTasksUi((s) => s.openCreate);
  const actions = useTaskActions();
  const [view, setView] = useState<View>(readView);
  // ⌘K "Abrir el calendario de copias" while this screen is open (on mount, `readView`).
  useEffect(
    () =>
      useTasksUi.subscribe((state) => {
        if (state.requestedView) {
          setView(state.requestedView);
          useTasksUi.setState({ requestedView: null });
        }
      }),
    [],
  );
  const [search, setSearch] = useState('');
  const [toDelete, setToDelete] = useState<PlanDto | null>(null);

  const all = useMemo(() => plans.data ?? [], [plans.data]);
  const visible = useMemo(
    () =>
      filterPlans(all, search, serverFilter).filter(
        (p) => (groupFilter.length === 0 || groupFilter.includes(p.groupId ?? UNGROUPED)) && matchesStateFilter(p, stateFilter),
      ),
    [all, search, serverFilter, groupFilter, stateFilter],
  );
  const sections = useMemo(() => groupPlans(visible, groups.data ?? []), [visible, groups.data]);
  const counts = countByState(all);
  const filterServer = servers.data?.find((s) => s.id === serverFilter);

  const changeView = (v: View) => {
    setView(v);
    try {
      globalThis.localStorage?.setItem(VIEW_KEY, v);
    } catch {
      // storage unavailable: the choice lives in memory
    }
  };

  return (
    <Screen
      title={t('tasks.title')}
      summary={
        plans.data && (
          <>
            <span className="text-fg-1">{t('tasks.summary.total', { count: all.length })}</span>
            {counts.map(({ state, count }) => (
              <span key={state} className="inline-flex items-center gap-1.5">
                <StateIcon state={state} size={13} />
                <span className="num text-fg-1">{count}</span>
                <span className="text-fg-3">{t(`lineState.${state}`)}</span>
              </span>
            ))}
          </>
        )
      }
      actions={
        <Button variant="primary" icon={<ListPlus size={15} aria-hidden />} onClick={() => openCreate(serverFilter ?? undefined)}>
          {t('tasks.newTask')}
        </Button>
      }
      toolbar={
        <div className="flex items-center gap-3 pb-4">
          <TextInput
            type="search"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t('tasks.search')}
            aria-label={t('tasks.search')}
            leading={<Search size={14} />}
            className="w-72"
          />
          <AnimatePresence>
            {filterServer && (
              <motion.span
                initial={{ opacity: 0, scale: reduced ? 1 : 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: reduced ? 1 : 0.9 }}
                transition={reduced ? reducedPreset : quick}
                className="inline-flex h-7 items-center gap-1.5 rounded-full border border-info/40 bg-tint-info pr-1 pl-2.5 text-xs font-medium text-info"
              >
                <Server size={12} aria-hidden />
                {t('tasks.serverFilter', { name: filterServer.name })}
                <button
                  type="button"
                  aria-label={t('tasks.clearServerFilter')}
                  onClick={() => setServerFilter(null)}
                  className="grid size-5 place-items-center rounded-full hover:bg-hover"
                >
                  <X size={12} aria-hidden />
                </button>
              </motion.span>
            )}
          </AnimatePresence>
          <AnimatePresence>
            {stateFilter && (
              <motion.span
                initial={{ opacity: 0, scale: reduced ? 1 : 0.9 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: reduced ? 1 : 0.9 }}
                transition={reduced ? reducedPreset : quick}
                data-testid="tasks-state-filter"
                className="inline-flex h-7 items-center gap-1.5 rounded-full border border-info/40 bg-tint-info pr-1 pl-2.5 text-xs font-medium text-info"
              >
                {t('tasks.stateFilter', { state: t(`tasks.stateFilters.${stateFilter}`) })}
                <button
                  type="button"
                  aria-label={t('tasks.clearStateFilter')}
                  onClick={() => setStateFilter(null)}
                  className="grid size-5 place-items-center rounded-full hover:bg-hover"
                >
                  <X size={12} aria-hidden />
                </button>
              </motion.span>
            )}
          </AnimatePresence>
          <GroupFilterChips value={groupFilter} onChange={setGroupFilter} />
          {hasGroups && (
            <button
              type="button"
              aria-pressed={groupBy}
              onClick={() => setGroupBy(!groupBy)}
              className={cx(
                'ml-auto flex h-8 shrink-0 items-center gap-1.5 rounded-sm border px-2.5 text-xs font-medium transition-colors',
                groupBy ? 'border-border-2 bg-hover text-fg-1' : 'border-transparent text-fg-2 hover:bg-hover hover:text-fg-1',
              )}
            >
              <FolderTree size={14} aria-hidden />
              {t('groups.tasks.groupBy')}
            </button>
          )}
          <Segmented
            className={hasGroups ? undefined : 'ml-auto'}
            label={t('tasks.view.label')}
            value={view}
            onChange={changeView}
            options={[
              { value: 'table', label: t('tasks.view.table'), icon: <Rows3 size={14} aria-hidden /> },
              { value: 'cards', label: t('tasks.view.cards'), icon: <LayoutGrid size={14} aria-hidden /> },
              { value: 'calendar', label: tDaily('calendar.tab'), icon: <CalendarDays size={14} aria-hidden /> },
            ]}
          />
        </div>
      }
    >
      {view === 'calendar' && plans.data && all.length > 0 ? (
        <CalendarView />
      ) : plans.isError && !plans.data ? (
        <LoadError error={plans.error} onRetry={() => void plans.refetch()} />
      ) : !plans.data ? (
        <div className="flex flex-col gap-2">
          {Array.from({ length: 5 }, (_, i) => (
            <Skeleton key={i} className="h-[68px]" />
          ))}
        </div>
      ) : all.length === 0 ? (
        <EmptyTasks onCreate={() => openCreate()} />
      ) : visible.length === 0 ? (
        <p className="py-16 text-center text-sm text-fg-3">{t('tasks.empty.filtered')}</p>
      ) : hasGroups && groupBy ? (
        <div className="flex flex-col gap-7">
          {sections.map(({ key, group, plans: members }) => (
            <section key={key} aria-labelledby={`tasks-${key}`} className="flex flex-col gap-2.5">
              <h2 id={`tasks-${key}`} className="flex items-center gap-2 px-1 text-md font-semibold text-fg-1">
                <GroupDot identity={group?.identity ?? null} size={18} icon />
                {group?.name ?? t('groups.ungrouped')}
                <span className="num text-xs font-normal text-fg-3">{t('groups.tasks', { count: members.length })}</span>
              </h2>
              {view === 'table' ? (
                <TaskTable plans={members} actions={actions} onDelete={setToDelete} />
              ) : (
                <TaskCards plans={members} actions={actions} onDelete={setToDelete} />
              )}
            </section>
          ))}
        </div>
      ) : view === 'table' ? (
        <TaskTable plans={visible} actions={actions} onDelete={setToDelete} />
      ) : (
        <TaskCards plans={visible} actions={actions} onDelete={setToDelete} />
      )}
      <ConfirmDialog
        open={toDelete !== null}
        onOpenChange={(open) => !open && setToDelete(null)}
        title={t('tasks.delete.title', { name: toDelete?.name ?? '' })}
        icon={<Trash2 size={18} className="text-err" aria-hidden />}
        confirmLabel={t('tasks.delete.confirm')}
        pending={actions.removing}
        onConfirm={() => toDelete && actions.remove(toDelete, () => setToDelete(null))}
      >
        {t('tasks.delete.body')}
      </ConfirmDialog>
    </Screen>
  );
}

function EmptyTasks({ onCreate }: { onCreate: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="mx-auto flex max-w-md flex-col items-center py-24 text-center">
      <span className="grid size-12 place-items-center rounded-lg border border-dashed border-border-2 text-fg-3">
        <ListPlus size={20} aria-hidden />
      </span>
      <h2 className="mt-5 text-xl font-semibold tracking-[-0.02em]">{t('tasks.empty.title')}</h2>
      <p className="mt-2 text-sm leading-relaxed text-fg-2">{t('tasks.empty.body')}</p>
      <Button variant="primary" className="mt-6" icon={<ListPlus size={15} aria-hidden />} onClick={onCreate}>
        {t('tasks.newTask')}
      </Button>
    </div>
  );
}
