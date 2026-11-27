/**
 * Ephemeral state of the Containers tab (zustand): the view, the filters, the selection
 * and what is folded. The grouping choice is remembered (SDD §14.8).
 */
import { create } from 'zustand';
import type { ContainerStatus } from '@/lib/contracts-containers';

export type ContainerView = 'servers' | 'groups';
const VIEW_KEY = 'arka.containers.view';

function initialView(): ContainerView {
  try {
    return globalThis.localStorage?.getItem(VIEW_KEY) === 'groups' ? 'groups' : 'servers';
  } catch {
    return 'servers';
  }
}

export interface Selected {
  serverId: string;
  containerId: string;
}

interface ContainersUi {
  view: ContainerView;
  search: string;
  onlyProblems: boolean;
  traffic: boolean;
  statuses: ContainerStatus[];
  serverFilter: string[];
  groupFilter: string[];
  selected: Selected | null;
  /** Multi-selection (⇧ + click) for "Nuevo grupo con la selección". */
  picked: Selected[];
  folded: Record<string, boolean>;
  /** A server to center on (the badge of the schematic). */
  focusServerId: string | null;
  /** The group editor: `null` closed, `'new'` or a group id. */
  editing: string | 'new' | null;
  setView(view: ContainerView): void;
  setSearch(search: string): void;
  toggleOnlyProblems(): void;
  toggleTraffic(): void;
  toggleStatus(status: ContainerStatus): void;
  toggleServer(id: string): void;
  toggleGroup(id: string): void;
  clearFilters(): void;
  select(selected: Selected | null): void;
  togglePicked(selected: Selected): void;
  clearPicked(): void;
  toggleFold(key: string): void;
  focusServer(id: string | null): void;
  edit(target: string | 'new' | null): void;
}

const toggle = <T>(list: readonly T[], item: T): T[] => (list.includes(item) ? list.filter((x) => x !== item) : [...list, item]);

export const useContainersUi = create<ContainersUi>()((set) => ({
  view: initialView(),
  search: '',
  onlyProblems: false,
  traffic: false,
  statuses: [],
  serverFilter: [],
  groupFilter: [],
  selected: null,
  picked: [],
  folded: {},
  focusServerId: null,
  editing: null,
  setView: (view) => {
    try {
      globalThis.localStorage?.setItem(VIEW_KEY, view);
    } catch {
      // ignore unavailable storage
    }
    set({ view });
  },
  setSearch: (search) => set({ search }),
  toggleOnlyProblems: () => set((s) => ({ onlyProblems: !s.onlyProblems })),
  toggleTraffic: () => set((s) => ({ traffic: !s.traffic })),
  toggleStatus: (status) => set((s) => ({ statuses: toggle(s.statuses, status) })),
  toggleServer: (id) => set((s) => ({ serverFilter: toggle(s.serverFilter, id) })),
  toggleGroup: (id) => set((s) => ({ groupFilter: toggle(s.groupFilter, id) })),
  clearFilters: () => set({ search: '', onlyProblems: false, statuses: [], serverFilter: [], groupFilter: [] }),
  select: (selected) => set({ selected }),
  togglePicked: (p) =>
    set((s) => ({
      picked: s.picked.some((x) => x.containerId === p.containerId) ? s.picked.filter((x) => x.containerId !== p.containerId) : [...s.picked, p],
    })),
  clearPicked: () => set({ picked: [] }),
  toggleFold: (key) => set((s) => ({ folded: { ...s.folded, [key]: !s.folded[key] } })),
  focusServer: (focusServerId) => set({ focusServerId }),
  edit: (editing) => set({ editing }),
}));
