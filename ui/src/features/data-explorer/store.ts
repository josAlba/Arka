/**
 * Ephemeral state of the data explorer (SDD §14.13): which version the dialog before opening
 * shows and which explorer window is open. The sessions themselves live in the backend.
 */
import { create } from 'zustand';

interface ExplorerUi {
  /** The dialog before opening (a version id). */
  prepare: string | null;
  /** The open explorer window. */
  explorerId: string | null;
  openPrepare(versionId: string): void;
  closePrepare(): void;
  openWindow(explorerId: string): void;
  closeWindow(): void;
}

export const useExplorerUi = create<ExplorerUi>((set) => ({
  prepare: null,
  explorerId: null,
  openPrepare: (versionId) => set({ prepare: versionId }),
  closePrepare: () => set({ prepare: null }),
  openWindow: (explorerId) => set({ explorerId, prepare: null }),
  closeWindow: () => set({ explorerId: null }),
}));
