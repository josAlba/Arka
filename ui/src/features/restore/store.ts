/**
 * Ephemeral state of the Restore screen (zustand): the request that (re)opens the wizard with a
 * preset (navigation, a resource or a server of the schematic, a version of the registry, ⌘K,
 * "Deshacer"), the job the screen follows once started, and the detail open over any screen.
 */
import { create } from 'zustand';
import { navigate } from '@/app/router';
import type { RestorePreset } from './model/draft';

export interface WizardRequest {
  seq: number;
  preset: RestorePreset;
}

interface RestoreUiState {
  request: WizardRequest;
  /** The job shown in place of the wizard (live, then its result). */
  following: string | null;
  /** History detail (Gantt + log) open over any screen. */
  detailId: string | null;
  /** Opens the wizard (and the screen) with a preset. */
  open: (preset?: RestorePreset) => void;
  follow: (restoreId: string | null) => void;
  openDetail: (restoreId: string | null) => void;
}

let seq = 0;

export const useRestoreUi = create<RestoreUiState>()((set) => ({
  request: { seq: 0, preset: {} },
  following: null,
  detailId: null,
  open: (preset = {}) => {
    set({ request: { seq: ++seq, preset }, following: null });
    navigate('restore');
  },
  follow: (following) => set({ following }),
  openDetail: (detailId) => set({ detailId }),
}));
