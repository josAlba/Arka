import { useViewportStore } from '@xyflow/react';
import { Search } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { LineState } from '@/lib/contracts';
import { useLowDetail } from '../hooks/useLowDetail';
import { groupRouteId, resourceNodeId, type Graph } from '../model/graph';
import { useSchematicUi } from '../store';
import { StateIcon } from './StateIcon';

const priority: Record<LineState, number> = {
  copying: 0, restoring: 0, error: 1, warning: 2, offline: 3, pending: 4, healthy: 5, disabled: 6,
};

export function ZoomLevel() {
  const percent = useViewportStore((s) => Math.round(s.transform[2] * 100));
  return <span className="num w-10 text-center text-2xs text-fg-2">{percent}%</span>;
}

/** Outside the scaled viewport: the task names stay readable even when the map fits hundreds of nodes. */
export function TaskIndex({ graph }: { graph: Graph }) {
  const { t } = useTranslation();
  const low = useLowDetail();
  const [query, setQuery] = useState('');
  const setHover = useSchematicUi((s) => s.setHover);
  const requestFocus = useSchematicUi((s) => s.requestFocus);
  const rows = useMemo(() => {
    const tasks = graph.nodes.flatMap((node) => {
      if (node.kind !== 'server' && node.kind !== 'folded') return [];
      const members = node.kind === 'server' ? [node.data.server] : node.data.servers;
      const servers = new Map(members.map((s) => [s.id, s.name]));
      return node.data.resources.map((resource) => ({
        resource,
        routeId: node.kind === 'folded' ? groupRouteId(node.data.key) : resource.serverId,
        name: servers.get(resource.serverId) ?? '',
        target: node.kind === 'server' && node.data.mode === 'branch' ? resourceNodeId(resource.id) : node.id,
      }));
    });
    return tasks.sort((a, b) => priority[a.resource.lineState] - priority[b.resource.lineState] || a.name.localeCompare(b.name));
  }, [graph.nodes]);
  if (!low || !rows.length) return null;
  const needle = query.trim().toLocaleLowerCase();
  const matches = rows.filter(({ name, resource }) => (name + ' ' + resource.title).toLocaleLowerCase().includes(needle));
  const focus = (id: string) => {
    setHover(null);
    setQuery('');
    requestFocus(id);
  };
  return (
    <aside
      aria-label={t('schematic.taskIndex.title')}
      className="glass absolute left-4 z-10 flex w-[248px] flex-col overflow-hidden rounded-node border border-border-1 shadow-node"
      style={{ top: graph.grouped ? 68 : 16, bottom: 'calc(var(--dock-h, 0px) + 64px)' }}
    >
      <div className="p-3">
        <h2 className="mb-2 flex justify-between text-sm font-semibold">
          {t('schematic.taskIndex.title')}<span className="num text-fg-2">{matches.length} / {rows.length}</span>
        </h2>
        <label className="flex items-center gap-2 rounded-sm border border-border-2 bg-bg-1 px-2 text-fg-2 focus-within:border-info">
          <Search size={14} aria-hidden />
          <input type="search" className="h-8 min-w-0 flex-1 text-sm text-fg-1 placeholder:text-fg-3"
            aria-label={t('schematic.taskIndex.search')} placeholder={t('schematic.taskIndex.search')}
            value={query} // A hovered row can vanish without a mouseleave.
            onChange={(e) => { setHover(null); setQuery(e.target.value); }}
            onKeyDown={(e) => { if (e.key === 'Enter' && matches[0]) focus(matches[0].target); }} />
        </label>
      </div>
      <div className="min-h-0 overflow-y-auto overscroll-contain px-2 pb-2">
        {!matches.length && <p className="p-2 text-sm text-fg-2">{t('schematic.taskIndex.empty')}</p>}
        {matches.map(({ name, resource, target, routeId }) => (
          <button type="button" key={resource.id} onClick={() => focus(target)}
            onMouseEnter={() => setHover({ kind: 'plan', serverId: routeId, planId: resource.id })}
            onMouseLeave={() => setHover(null)}
            title={t('schematic.taskIndex.zoom', { name: name + ' · ' + resource.title })}
            className="flex w-full items-center gap-2 rounded-sm px-2 py-2 text-left transition-colors hover:bg-hover">
            <StateIcon state={resource.lineState} className="shrink-0" />
            <span className="min-w-0 flex-1">
              <span className="flex justify-between gap-1">
                <strong className="truncate text-sm font-semibold">{name}</strong>
                <span className="shrink-0 text-2xs text-fg-2">{t(`lineState.${resource.lineState}`)}</span>
              </span>
              <span className="block truncate text-xs text-fg-2">{resource.title}</span>
            </span>
          </button>
        ))}
      </div>
    </aside>
  );
}
