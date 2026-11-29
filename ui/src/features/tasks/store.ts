/**
 * Task wizard (create / edit), opened from anywhere: the Tasks screen, the
 * schematic side panel ("Editar") and ⌘K ("Nueva tarea"). Plus the server
 * filter of the Tasks screen (link from a server card).
 */
import { create } from 'zustand';
import type { AccessKind, LocalFolderDto } from '@/lib/contracts';
import type { StateFilter } from './model/list';

/** A database already chosen (the Bases de datos tab): its access (the engine) or the path of a SQLite file. */
export interface DatabasePreset {
  database: string;
  access?: AccessKind;
  sqlitePath?: string;
}

export type TaskWizardRequest =
  | { mode: 'create'; serverId?: string; database?: DatabasePreset; folder?: LocalFolderDto }
  | { mode: 'edit'; planId: string };

interface TasksUiState {
  wizard: TaskWizardRequest | null;
  /** Tasks screen filtered by server (null = all). */
  serverFilter: string | null;
  /** Server groups shown (`UNGROUPED` included; empty = all). */
  groupFilter: string[];
  /** The task list is split in sections by server group. */
  groupBy: boolean;
  setGroupFilter: (groups: string[]) => void;
  setGroupBy: (groupBy: boolean) => void;
  /** `database`: a database of that server already chosen (the Bases de datos tab). */
  openCreate: (serverId?: string, database?: DatabasePreset) => void;
  /** «Crear tarea de esta carpeta»: a files task of the `Local` access of a server, at its folder. */
  openCreateFromFolder: (serverId: string, folder: LocalFolderDto) => void;
  openEdit: (planId: string) => void;
  closeWizard: () => void;
  setServerFilter: (serverId: string | null) => void;
  /** Tasks filtered by a group of states (a KPI of the schematic; null = all). */
  stateFilter: StateFilter | null;
  setStateFilter: (filter: StateFilter | null) => void;
  /** A view asked from outside (⌘K "Abrir el calendario"), taken by the Tasks screen. */
  requestedView: 'table' | 'cards' | 'calendar' | null;
}

const GROUP_BY_KEY = 'arka.tasks.groupBy';

function readGroupBy(): boolean {
  try {
    return globalThis.localStorage?.getItem(GROUP_BY_KEY) === 'true';
  } catch {
    return false;
  }
}

export const useTasksUi = create<TasksUiState>()((set) => ({
  wizard: null,
  serverFilter: null,
  groupFilter: [],
  groupBy: readGroupBy(),
  setGroupFilter: (groupFilter) => set({ groupFilter }),
  setGroupBy: (groupBy) => {
    try {
      globalThis.localStorage?.setItem(GROUP_BY_KEY, String(groupBy));
    } catch {
      // storage unavailable: the choice lives in memory
    }
    set({ groupBy });
  },
  openCreate: (serverId, database) =>
    set({ wizard: serverId ? { mode: 'create', serverId, ...(database ? { database } : {}) } : { mode: 'create' } }),
  openCreateFromFolder: (serverId, folder) => set({ wizard: { mode: 'create', serverId, folder } }),
  openEdit: (planId) => set({ wizard: { mode: 'edit', planId } }),
  closeWizard: () => set({ wizard: null }),
  setServerFilter: (serverFilter) => set({ serverFilter }),
  stateFilter: null,
  setStateFilter: (stateFilter) => set({ stateFilter }),
  requestedView: null,
}));
