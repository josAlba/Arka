/** "Go to Ajustes → Actualizaciones" (top bar, quick panel, tray menu): the screen scrolls there. */
import { create } from 'zustand';
import { navigate } from '@/app/router';

interface UpdatesUi {
  /** Ajustes has to scroll to the section. */
  pending: boolean;
  done: () => void;
}

export const useUpdatesUi = create<UpdatesUi>()((set) => ({
  pending: false,
  done: () => set({ pending: false }),
}));

export function openUpdates(): void {
  useUpdatesUi.setState({ pending: true });
  navigate('settings');
}
