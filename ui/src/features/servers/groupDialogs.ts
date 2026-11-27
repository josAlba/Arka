/**
 * Group dialogs (rename / colour, delete, manage), opened from anywhere: the schematic
 * headers, the Servers sections and ⌘K. Mounted once at the root (`GroupDialogsHost`).
 */
import { create } from 'zustand';

export type GroupDialog =
  | { kind: 'edit'; groupId: string; focus: 'name' | 'color' }
  | { kind: 'delete'; groupId: string }
  | { kind: 'manage'; create?: boolean };

interface GroupDialogsState {
  dialog: GroupDialog | null;
  open: (dialog: GroupDialog) => void;
  close: () => void;
}

export const useGroupDialogs = create<GroupDialogsState>()((set) => ({
  dialog: null,
  open: (dialog) => set({ dialog }),
  close: () => set({ dialog: null }),
}));
