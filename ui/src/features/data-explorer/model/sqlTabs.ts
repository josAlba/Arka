/** The query tabs of the SQL view and their history (pure helpers + a small store). */
import { create } from 'zustand';
import type { ExplorerQueryResultDto } from '@/lib/contracts-explorer';

export interface SqlTab {
  id: string;
  n: number;
  sql: string;
  result?: ExplorerQueryResultDto;
  /** The id of the statement running (for "Detener"). */
  running?: string;
}

export interface SqlTabsState {
  tabs: SqlTab[];
  active: string;
  history: string[];
}

export const HISTORY_MAX = 30;
const HISTORY_KEY = 'arka.explorer.history';

let seq = 0;
export const newId = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${(++seq).toString(36)}`;

export function initialTabs(sql = ''): SqlTabsState {
  const id = newId('tab');
  return { tabs: [{ id, n: 1, sql }], active: id, history: loadHistory() };
}

export function addTab(s: SqlTabsState, sql = ''): SqlTabsState {
  const id = newId('tab');
  const n = Math.max(0, ...s.tabs.map((t) => t.n)) + 1;
  return { ...s, tabs: [...s.tabs, { id, n, sql }], active: id };
}

export function closeTab(s: SqlTabsState, id: string): SqlTabsState {
  const only = s.tabs.length === 1 ? s.tabs[0] : undefined;
  if (only) return { ...s, tabs: [{ id: only.id, n: 1, sql: '' }], active: only.id };
  const i = s.tabs.findIndex((t) => t.id === id);
  const tabs = s.tabs.filter((t) => t.id !== id);
  const active = s.active === id ? (tabs[Math.max(0, i - 1)]?.id ?? tabs[0]?.id ?? '') : s.active;
  return { ...s, tabs, active };
}

export function patchTab(s: SqlTabsState, id: string, patch: Partial<SqlTab>): SqlTabsState {
  return { ...s, tabs: s.tabs.map((t) => (t.id === id ? { ...t, ...patch } : t)) };
}

/** Newest first, without duplicates, at most {@link HISTORY_MAX}. */
export function remember(history: string[], sql: string): string[] {
  const clean = sql.trim();
  if (!clean) return history;
  return [clean, ...history.filter((h) => h !== clean)].slice(0, HISTORY_MAX);
}

function loadHistory(): string[] {
  try {
    const raw = globalThis.localStorage?.getItem(HISTORY_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string').slice(0, HISTORY_MAX) : [];
  } catch {
    return [];
  }
}

export function saveHistory(history: string[]): void {
  try {
    globalThis.localStorage?.setItem(HISTORY_KEY, JSON.stringify(history));
  } catch {
    // storage unavailable: the history lives for this session only
  }
}

interface SqlStore {
  /** Per explorer. */
  byExplorer: Record<string, SqlTabsState>;
  get(explorerId: string, seed: string): SqlTabsState;
  update(explorerId: string, fn: (s: SqlTabsState) => SqlTabsState): void;
  drop(explorerId: string): void;
}

export const useSqlTabs = create<SqlStore>((set, get) => ({
  byExplorer: {},
  get: (explorerId, seed) => get().byExplorer[explorerId] ?? initialTabs(seed),
  update: (explorerId, fn) =>
    set((s) => {
      const next = fn(s.byExplorer[explorerId] ?? initialTabs());
      if (next.history !== s.byExplorer[explorerId]?.history) saveHistory(next.history);
      return { byExplorer: { ...s.byExplorer, [explorerId]: next } };
    }),
  drop: (explorerId) =>
    set((s) => {
      const byExplorer = { ...s.byExplorer };
      delete byExplorer[explorerId];
      return { byExplorer };
    }),
}));
