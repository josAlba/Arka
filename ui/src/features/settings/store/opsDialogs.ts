/**
 * The dialogs of the operations (SDD §10.8), open over any screen (⌘K, the menus of a group or a
 * server, Ajustes): export / import the configuration and rebuild the registry.
 */
import { create } from 'zustand';

/** What "Exportar…" opens with (`null`: everything). */
export interface ExportPreselection {
  groupIds?: string[];
  serverIds?: string[];
  planIds?: string[];
}

interface OpsDialogsState {
  /** `undefined`: closed; `null`: open with everything selected. */
  exportWith: ExportPreselection | null | undefined;
  importOpen: boolean;
  rebuildOpen: boolean;
  openExport: (preselect?: ExportPreselection) => void;
  openImport: () => void;
  openRebuild: () => void;
  close: () => void;
}

export const useOpsDialogs = create<OpsDialogsState>()((set) => ({
  exportWith: undefined,
  importOpen: false,
  rebuildOpen: false,
  openExport: (preselect) => set({ exportWith: preselect ?? null, importOpen: false, rebuildOpen: false }),
  openImport: () => set({ exportWith: undefined, importOpen: true, rebuildOpen: false }),
  openRebuild: () => set({ exportWith: undefined, importOpen: false, rebuildOpen: true }),
  close: () => set({ exportWith: undefined, importOpen: false, rebuildOpen: false }),
}));
