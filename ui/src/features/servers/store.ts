/**
 * Server editor (register / edit), opened from anywhere: the Servers screen,
 * the schematic ("+" node, empty state), the task wizard and ⌘K.
 */
import { create } from 'zustand';

export type ServerEditorRequest =
  | { mode: 'create'; onCreated?: (serverId: string) => void }
  | { mode: 'edit'; serverId: string; appearance?: boolean };

interface ServerEditorState {
  request: ServerEditorRequest | null;
  openCreate: (onCreated?: (serverId: string) => void) => void;
  openEdit: (serverId: string, options?: { appearance?: boolean }) => void;
  close: () => void;
}

export const useServerEditor = create<ServerEditorState>()((set) => ({
  request: null,
  openCreate: (onCreated) => set({ request: onCreated ? { mode: 'create', onCreated } : { mode: 'create' } }),
  openEdit: (serverId, options) => set({ request: { mode: 'edit', serverId, ...(options?.appearance ? { appearance: true } : {}) } }),
  close: () => set({ request: null }),
}));
