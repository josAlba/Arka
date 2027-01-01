/** Main screen: the live schematic servers → resources → this Mac (SDD §14.3). */
import { List, Plus } from 'lucide-react';
import { navigate } from '@/app/router';
import { ReactFlowProvider } from '@xyflow/react';
import { AnimatePresence } from 'motion/react';
import { useCallback, useEffect, useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { useSchematic } from '@/lib/ipc';
import { AddServerDialog } from './components/AddServerDialog';
import { EmptyState } from './components/EmptyState';
import { GroupChips } from './components/GroupChips';
import { MacPanel } from './components/panel/MacPanel';
import { ResourcePanel } from './components/panel/ResourcePanel';
import { ServerPanel } from './components/panel/server/ServerPanel';
import { SidePanel } from './components/panel/SidePanel';
import { SchematicCanvas } from './components/SchematicCanvas';
import { useLayoutPersistence } from './hooks/useLayoutPersistence';
import { PauseBand } from '@/features/tray/components/PauseBand';
import { useSchematicUi } from './store';

/** Above this many servers the map starts folded (one line per server). */
const LARGE_INVENTORY = 12;

export default function SchematicScreen() {
  const { t } = useTranslation();
  const schematic = useSchematic();
  const selection = useSchematicUi((s) => s.selection);
  const select = useSchematicUi((s) => s.select);
  const dto = schematic.data;
  // The personal layout (SDD §14.3): the canvas waits for it, so it never jumps.
  const layoutReady = useLayoutPersistence(dto);
  const setDefaultCollapsed = useSchematicUi((s) => s.setDefaultCollapsed);
  const serverCount = dto?.servers.length ?? 0;
  useEffect(() => setDefaultCollapsed(serverCount > LARGE_INVENTORY), [serverCount, setDefaultCollapsed]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') select(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [select]);

  const selectedServerId = selection?.kind === 'server' ? selection.serverId : null;
  const serverResources = useMemo(
    () => (selectedServerId ? (dto?.resources ?? []).filter((r) => r.serverId === selectedServerId) : []),
    [dto?.resources, selectedServerId],
  );
  const close = useCallback(() => select(null), [select]);

  if (schematic.isError) {
    return (
      <div className="grid h-full place-items-center">
        <div className="flex flex-col items-center gap-3 text-sm text-fg-2">
          <p>{t('schematic.loadError', { message: schematic.error instanceof Error ? schematic.error.message : '' })}</p>
          <Button onClick={() => void schematic.refetch()}>{t('schematic.retry')}</Button>
        </div>
      </div>
    );
  }

  const resource = selection?.kind === 'plan' ? dto?.resources.find((r) => r.id === selection.planId) : undefined;
  const serverNode = selection?.kind === 'server' ? dto?.servers.find((s) => s.id === selection.serverId) : undefined;

  return (
    <div className="relative h-full w-full">
      <ReactFlowProvider>{dto && layoutReady && <SchematicCanvas dto={dto} />}</ReactFlowProvider>
      {dto && dto.servers.length === 0 && <EmptyState />}
      {dto && dto.servers.length > 0 && <GroupChips dto={dto} />}
      {/* Stacked, so the pause band never covers the map actions. */}
      <div className="pointer-events-none absolute top-3 right-4 z-20 flex flex-col items-end gap-2 *:pointer-events-auto">
        {dto && dto.servers.length > 0 && !selection && (
          <div className="flex gap-2">
            <Button icon={<List size={16} aria-hidden />} onClick={() => navigate('tasks')}>{t('schematic.list')}</Button>
            <Button variant="primary" icon={<Plus size={16} aria-hidden />} onClick={() => useSchematicUi.getState().setAddServerOpen(true)}>
              {t('schematic.add.title')}
            </Button>
          </div>
        )}
        <PauseBand />
      </div>
      <AnimatePresence>
        {selection?.kind === 'plan' && resource && dto && (
          <SidePanel key={`plan-${resource.id}`} origin={selection.origin} label={resource.title}>
            <ResourcePanel
              resource={resource}
              server={dto.servers.find((s) => s.id === resource.serverId)}
              onClose={() => select(null)}
            />
          </SidePanel>
        )}
        {selection?.kind === 'server' && serverNode && dto && (
          <SidePanel key={`server-${serverNode.id}`} origin={selection.origin} label={serverNode.name}>
            <ServerPanel node={serverNode} resources={serverResources} onClose={close} />
          </SidePanel>
        )}
        {selection?.kind === 'mac' && dto && (
          <SidePanel key="mac" origin={selection.origin} label={dto.localNode.hostName}>
            <MacPanel dto={dto} onClose={() => select(null)} />
          </SidePanel>
        )}
      </AnimatePresence>
      <AddServerDialog />
    </div>
  );
}
