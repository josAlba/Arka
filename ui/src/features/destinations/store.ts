/** UI state of the destinations (zustand): the open detail and the wizard (with a volume picked from the schematic). */
import { create } from 'zustand';

interface DestinationsUi {
  detailId: string | null;
  wizardOpen: boolean;
  /** The ghost node of the schematic opens the wizard with its volume chosen. */
  wizardVolume: string | null;
  openDetail: (id: string | null) => void;
  openWizard: (volumeUuid?: string) => void;
  closeWizard: () => void;
}

export const useDestinationsUi = create<DestinationsUi>((set) => ({
  detailId: null,
  wizardOpen: false,
  wizardVolume: null,
  openDetail: (detailId) => set({ detailId }),
  openWizard: (volumeUuid) => set({ wizardOpen: true, wizardVolume: volumeUuid ?? null }),
  closeWizard: () => set({ wizardOpen: false, wizardVolume: null }),
}));
