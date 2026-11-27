/**
 * The Containers tab (SDD §14.8, ADR-010): *¿están en marcha los servicios de mis
 * servidores?*, *¿cuál consume de más?*, *¿cuál se ha caído o se reinicia en bucle?*.
 * A schematic of its own (no "Este Mac": nothing travels to the Mac), read-only.
 */
import { ReactFlowProvider } from '@xyflow/react';
import { Boxes } from 'lucide-react';
import { AnimatePresence } from 'motion/react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Button, ConfirmDialog } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';
import { useContainerEvents, useContainerMap, useContainerWatch, useDeleteContainerGroup, useSetContainerMonitoringPaused } from '@/lib/ipc-containers';
import { useToasts } from '@/shell/toasts';
import { ContainerCanvas } from './components/ContainerCanvas';
import { ContainerPanel } from './components/ContainerPanel';
import { GroupEditorDialog } from './components/GroupEditorDialog';
import { KpiStrip } from './components/KpiStrip';
import { PausedBanner } from './components/PausedBanner';
import { Toolbar } from './components/Toolbar';
import { buildGraph } from './model/graph';
import { useContainersUi } from './store';
import './containers.css';

function EmptyState() {
  const { t } = useTranslation('containers');
  return (
    <div className="grid h-full place-items-center px-6" data-testid="containers-empty">
      <div className="flex max-w-md flex-col items-center gap-3 text-center">
        <span className="grid size-12 place-items-center rounded-full bg-hover text-fg-2">
          <Boxes size={22} aria-hidden />
        </span>
        <h2 className="text-lg font-semibold text-fg-1">{t('empty.title')}</h2>
        <p className="text-sm leading-relaxed text-fg-2">{t('empty.body')}</p>
        <Button variant="secondary" onClick={() => navigate('servers')}>
          {t('empty.action')}
        </Button>
      </div>
    </div>
  );
}

export default function ContainersScreen() {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  useContainerEvents();
  const { data: map } = useContainerMap();
  const ui = useContainersUi();
  const pause = useSetContainerMonitoringPaused();
  const remove = useDeleteContainerGroup();
  const toast = useToasts((s) => s.push);
  // Every server shown is being looked at while the tab is visible (SDD §10.5).
  useContainerWatch(map?.servers.map((s) => s.id) ?? [], true);

  const graph = useMemo(
    () =>
      map
        ? buildGraph(map, ui.view, { search: ui.search, onlyProblems: ui.onlyProblems, statuses: ui.statuses, servers: ui.serverFilter, groups: ui.groupFilter }, ui.folded)
        : null,
    [map, ui.view, ui.search, ui.onlyProblems, ui.statuses, ui.serverFilter, ui.groupFilter, ui.folded],
  );

  if (!map || !graph) return <div className="h-full" aria-busy="true" />;
  if (map.servers.length === 0) return <EmptyState />;

  const deleting = ui.editing?.startsWith('delete:') ? map.groups.find((g) => `delete:${g.id}` === ui.editing) : undefined;
  const editing = ui.editing && !ui.editing.startsWith('delete:') ? (ui.editing === 'new' ? null : (map.groups.find((g) => g.id === ui.editing) ?? null)) : undefined;
  const setPaused = (paused: boolean) =>
    pause.mutate(paused, { onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, e) }) }) });

  return (
    <div className="flex h-full flex-col" data-testid="containers-screen">
      <div className="relative z-20 flex shrink-0 flex-col gap-2 px-6 pt-1 pb-3">
        <KpiStrip map={map} />
        <AnimatePresence initial={false}>{map.paused && <PausedBanner onResume={() => setPaused(false)} pending={pause.isPending} />}</AnimatePresence>
        <Toolbar map={map} paused={map.paused} onPause={setPaused} />
      </div>
      <div className="relative min-h-0 flex-1">
        {graph.shown === 0 && graph.nodes.length === 0 ? (
          <p className="grid h-full place-items-center text-sm text-fg-3">{t('noMatches')}</p>
        ) : (
          <ReactFlowProvider>
            <ContainerCanvas map={map} nodes={graph.nodes} edges={graph.edges} />
          </ReactFlowProvider>
        )}
        <AnimatePresence>{ui.selected && <ContainerPanel key={ui.selected.containerId} />}</AnimatePresence>
      </div>
      {editing !== undefined && (
        <GroupEditorDialog key={editing?.id ?? 'new'} map={map} group={editing} open onClose={() => ui.edit(null)} initialMembers={editing ? [] : ui.picked} />
      )}
      {deleting && (
        <ConfirmDialog
          open
          onOpenChange={(o) => !o && ui.edit(null)}
          title={t('groups.confirmDelete', { name: deleting.name })}
          confirmLabel={t('groups.delete')}
          pending={remove.isPending}
          onConfirm={() =>
            remove.mutate(deleting.id, {
              onSuccess: () => {
                toast({ tone: 'ok', text: t('groups.deleted', { name: deleting.name }) });
                ui.edit(null);
              },
              onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: errorText(tg, e) }) }),
            })
          }
        >
          <p className="text-sm text-fg-2">{t('groups.confirmDeleteBody')}</p>
        </ConfirmDialog>
      )}
    </div>
  );
}
