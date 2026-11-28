/** The group under a dragged container (it lights up while dragging). */
import { create } from 'zustand';

export const useDropTarget = create<{ over: string | null; set(over: string | null): void }>()((set) => ({
  over: null,
  set: (over) => set({ over }),
}));
