/**
 * The server wizard, opened from anywhere: the Servers screen and a server's detail, the
 * schematic ("+" node, empty state, server panel), the task wizard and ⌘K.
 */
import { create } from 'zustand';
import type { FormAccessKind } from './model/form';

export type ServerEditorRequest =
  | { mode: 'create'; onCreated?: (serverId: string) => void }
  /** The server itself (alias, host, group, appearance and settings), then its accesses. */
  | { mode: 'edit'; serverId: string; appearance?: boolean }
  /** "Añadir acceso": straight to "¿Qué quieres configurar?". */
  | { mode: 'addAccess'; serverId: string }
  /** Change one access: its steps, filled in. */
  | { mode: 'editAccess'; serverId: string; kind: FormAccessKind };

interface ServerEditorState {
  request: ServerEditorRequest | null;
  openCreate: (onCreated?: (serverId: string) => void) => void;
  openEdit: (serverId: string, options?: { appearance?: boolean }) => void;
  openAddAccess: (serverId: string) => void;
  openEditAccess: (serverId: string, kind: FormAccessKind) => void;
  close: () => void;
}

export const useServerEditor = create<ServerEditorState>()((set) => ({
  request: null,
  openCreate: (onCreated) => set({ request: onCreated ? { mode: 'create', onCreated } : { mode: 'create' } }),
  openEdit: (serverId, options) => set({ request: { mode: 'edit', serverId, ...(options?.appearance ? { appearance: true } : {}) } }),
  openAddAccess: (serverId) => set({ request: { mode: 'addAccess', serverId } }),
  openEditAccess: (serverId, kind) => set({ request: { mode: 'editAccess', serverId, kind } }),
  close: () => set({ request: null }),
}));
