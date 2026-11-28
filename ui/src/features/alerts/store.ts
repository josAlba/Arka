/** UI state of the notification centre: the dropdown of the bell and the alert in focus. */
import { create } from 'zustand';

interface AlertsUi {
  /** The dropdown of the bell. */
  panelOpen: boolean;
  setPanelOpen(open: boolean): void;
  /** The alert the full view scrolls to and highlights (a toast's "Ver"). */
  focusId: string | null;
  focus(id: string | null): void;
}

export const useAlertsUi = create<AlertsUi>()((set) => ({
  panelOpen: false,
  setPanelOpen: (panelOpen) => set({ panelOpen }),
  focusId: null,
  focus: (focusId) => set({ focusId }),
}));
