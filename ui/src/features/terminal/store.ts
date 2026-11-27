/**
 * Ephemeral state of the terminal panel (zustand): the tabs, which one is in front, how the
 * panel is shown and the font size. The sessions themselves (xterm.js, the I/O) live in
 * `session.ts`; nothing here is server state.
 */
import { create } from 'zustand';
import type { TerminalKind } from '@/lib/contracts-terminal';

export type TabStatus = 'connecting' | 'open' | 'exited' | 'lost' | 'failed';
/** `open`: the panel at its height; `collapsed`: only the tab strip; `full`: the whole window. */
export type PanelMode = 'open' | 'collapsed' | 'full';

export interface TerminalTab {
  /** Stable key of the tab (a reconnection keeps it; the session id changes). */
  key: string;
  serverId: string;
  serverName: string;
  cwd: string | null;
  kind: TerminalKind | null;
  terminalId: string | null;
  status: TabStatus;
  exitCode?: number | null;
  /** Error code of a failed open (`hostKeyUnknown`, `network`…). */
  error?: string;
  /** Technical detail of the error or of the lost connection. */
  detail?: string;
}

export const FONT_MIN = 10;
export const FONT_MAX = 22;
export const FONT_DEFAULT = 13;
export const HEIGHT_MIN = 160;
export const HEIGHT_DEFAULT = 300;

interface TerminalUi {
  tabs: TerminalTab[];
  active: string | null;
  mode: PanelMode;
  height: number;
  fontSize: number;
  searchOpen: boolean;
  addTab(tab: TerminalTab): void;
  patchTab(key: string, patch: Partial<TerminalTab>): void;
  removeTab(key: string): void;
  setActive(key: string): void;
  setMode(mode: PanelMode): void;
  setHeight(height: number): void;
  zoom(delta: number): void;
  setSearchOpen(open: boolean): void;
}

const FONT_KEY = 'arka.terminal.fontSize';

function storedFont(): number {
  try {
    const n = Number(globalThis.localStorage?.getItem(FONT_KEY));
    return Number.isFinite(n) && n >= FONT_MIN && n <= FONT_MAX ? n : FONT_DEFAULT;
  } catch {
    return FONT_DEFAULT;
  }
}

export const useTerminalUi = create<TerminalUi>()((set) => ({
  tabs: [],
  active: null,
  mode: 'open',
  height: HEIGHT_DEFAULT,
  fontSize: storedFont(),
  searchOpen: false,
  addTab: (tab) => set((s) => ({ tabs: [...s.tabs, tab], active: tab.key, mode: s.mode === 'collapsed' ? 'open' : s.mode })),
  patchTab: (key, patch) => set((s) => ({ tabs: s.tabs.map((t) => (t.key === key ? { ...t, ...patch } : t)) })),
  removeTab: (key) =>
    set((s) => {
      const index = s.tabs.findIndex((t) => t.key === key);
      const tabs = s.tabs.filter((t) => t.key !== key);
      const neighbour = tabs[Math.min(Math.max(index, 0), tabs.length - 1)];
      const active = s.active === key ? (neighbour?.key ?? null) : s.active;
      return { tabs, active, mode: tabs.length === 0 ? 'open' : s.mode, searchOpen: tabs.length === 0 ? false : s.searchOpen };
    }),
  setActive: (key) => set((s) => ({ active: key, mode: s.mode === 'collapsed' ? 'open' : s.mode })),
  setMode: (mode) => set({ mode }),
  setHeight: (height) => set({ height: Math.max(HEIGHT_MIN, Math.round(height)) }),
  zoom: (delta) =>
    set((s) => {
      const fontSize = Math.min(FONT_MAX, Math.max(FONT_MIN, s.fontSize + delta));
      try {
        globalThis.localStorage?.setItem(FONT_KEY, String(fontSize));
      } catch {
        // storage unavailable: the size lasts for this window
      }
      return { fontSize };
    }),
  setSearchOpen: (searchOpen) => set({ searchOpen }),
}));
