/**
 * Ephemeral state of the server file explorer (SDD §14.12): which server is open, where, the
 * open editor tabs and the transfer panel. Server data lives in react-query.
 */
import { create } from 'zustand';
import type { FileAccessKind } from '@/lib/contracts-files';

export interface ExplorerTarget {
  serverId: string;
  /** Folder to open (absent: the default place of the server). */
  path?: string;
  /** Access to browse with (absent: SFTP, then FTP, then local). */
  access?: FileAccessKind;
}

export interface EditorTab {
  /** `serverId|path`. */
  key: string;
  serverId: string;
  access: FileAccessKind;
  path: string;
  name: string;
  /** Unsaved changes (the dot of the tab). */
  dirty: boolean;
}

interface FilesUi {
  target: ExplorerTarget | null;
  /** Bumped by every `open`: the window navigates even when the server did not change. */
  seq: number;
  tabs: EditorTab[];
  activeTab: string | null;
  transfersOpen: boolean;
  open(target: ExplorerTarget): void;
  close(): void;
  openTab(tab: Omit<EditorTab, 'key' | 'dirty'>): void;
  closeTab(key: string): void;
  setActiveTab(key: string | null): void;
  setDirty(key: string, dirty: boolean): void;
  setTransfersOpen(open: boolean): void;
}

export const tabKey = (serverId: string, path: string) => `${serverId}|${path}`;

export const useFilesUi = create<FilesUi>((set, get) => ({
  target: null,
  seq: 0,
  tabs: [],
  activeTab: null,
  transfersOpen: false,
  open: (target) => {
    const switching = get().target?.serverId !== undefined && get().target?.serverId !== target.serverId;
    set((s) => ({ target, seq: s.seq + 1, ...(switching ? { tabs: [], activeTab: null } : {}) }));
  },
  close: () => set({ target: null, tabs: [], activeTab: null }),
  openTab: (tab) => {
    const key = tabKey(tab.serverId, tab.path);
    const known = get().tabs.some((t) => t.key === key);
    set((s) => ({ tabs: known ? s.tabs : [...s.tabs, { ...tab, key, dirty: false }], activeTab: key }));
  },
  closeTab: (key) =>
    set((s) => {
      const tabs = s.tabs.filter((t) => t.key !== key);
      const activeTab = s.activeTab === key ? (tabs[tabs.length - 1]?.key ?? null) : s.activeTab;
      return { tabs, activeTab };
    }),
  setActiveTab: (activeTab) => set({ activeTab }),
  setDirty: (key, dirty) => set((s) => ({ tabs: s.tabs.map((t) => (t.key === key && t.dirty !== dirty ? { ...t, dirty } : t)) })),
  setTransfersOpen: (transfersOpen) => set({ transfersOpen }),
}));
