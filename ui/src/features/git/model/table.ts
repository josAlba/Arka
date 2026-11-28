/**
 * The table of the Git tab (SDD §14.10): every repository of every server, its live state when it
 * arrives, filters, search and sorting. Presentation only: the repositories come from
 * `ListGitRepositories` and their state from `GetGitStatus` (the UI only counts what the status
 * lists and orders the rows).
 */
import type { AccessKind, IdentityDto } from '@/lib/contracts';
import type { GitMode, GitRepositoryDto, GitStatusDto } from '@/lib/contracts-git';

/** The live state of a row: loading, its status, or why it could not be read (server offline…). */
export type RowStatus = { kind: 'loading' } | { kind: 'ok'; status: GitStatusDto } | { kind: 'error'; message: string };

export interface GitRowServer {
  id: string;
  name: string;
  identity: IdentityDto | undefined;
  groupId?: string;
}

export interface GitRow {
  repo: GitRepositoryDto;
  server: GitRowServer;
  status: RowStatus;
}

/** Clean, or how many files are changed and how many are untracked. */
export function treeState(status: GitStatusDto): { clean: boolean; modified: number; untracked: number } {
  const untracked = status.changes.filter((c) => c.kind === 'untracked').length;
  const modified = status.changes.length - untracked;
  return { clean: status.changes.length === 0, modified, untracked };
}

/** The accesses that can hold a repository (and make the tab visible). */
export const REPO_ACCESSES: readonly AccessKind[] = ['sftp', 'ftp', 'local'];

export interface GitFilters {
  serverIds: string[];
  /** Server groups (`ungrouped` for the servers without one; empty = all). */
  groupIds: string[];
  modes: GitMode[];
  /** Only the repositories whose working tree has changes (rows still loading stay out). */
  changesOnly: boolean;
  search: string;
}

export const NO_FILTERS: GitFilters = { serverIds: [], groupIds: [], modes: [], changesOnly: false, search: '' };

const norm = (s: string) => s.normalize('NFD').replace(/\p{Diacritic}/gu, '').toLowerCase();

export function filterRows(rows: readonly GitRow[], f: GitFilters, ungrouped = 'ungrouped'): GitRow[] {
  const q = norm(f.search.trim());
  return rows.filter((r) => {
    if (f.serverIds.length > 0 && !f.serverIds.includes(r.server.id)) return false;
    if (f.groupIds.length > 0 && !f.groupIds.includes(r.server.groupId ?? ungrouped)) return false;
    if (f.modes.length > 0 && !f.modes.includes(r.repo.mode)) return false;
    if (f.changesOnly && !(r.status.kind === 'ok' && !treeState(r.status.status).clean)) return false;
    if (!q) return true;
    const branch = r.status.kind === 'ok' ? (r.status.status.branch ?? '') : '';
    return norm(`${r.repo.path} ${r.repo.name} ${branch} ${r.server.name}`).includes(q);
  });
}

export type GitSortKey = 'server' | 'path' | 'branch' | 'commit' | 'tree' | 'sync' | 'mode' | 'detected';
export interface GitSort {
  key: GitSortKey;
  desc: boolean;
}

/** Rows whose state is not loaded yet always go last, whatever the direction. */
function value(r: GitRow, key: GitSortKey): string | number | null {
  const s = r.status.kind === 'ok' ? r.status.status : null;
  switch (key) {
    case 'server':
      return norm(r.server.name);
    case 'path':
      return r.repo.path;
    case 'mode':
      return r.repo.mode;
    case 'detected':
      return r.repo.detectedAt;
    case 'branch':
      return s ? norm(s.branch ?? '') : null;
    case 'commit':
      return s?.head ? s.head.authoredAt : null;
    case 'tree':
      return s ? s.changes.length : null;
    case 'sync':
      return s ? s.ahead + s.behind : null;
  }
}

export function sortRows(rows: readonly GitRow[], sort: GitSort): GitRow[] {
  return [...rows].sort((a, b) => {
    const va = value(a, sort.key);
    const vb = value(b, sort.key);
    if (va === null || vb === null) return va === vb ? a.repo.path.localeCompare(b.repo.path) : va === null ? 1 : -1;
    const c = typeof va === 'number' && typeof vb === 'number' ? va - vb : String(va).localeCompare(String(vb));
    const tie = c === 0 ? norm(a.server.name).localeCompare(norm(b.server.name)) || a.repo.path.localeCompare(b.repo.path) : c;
    return sort.desc ? -tie : tie;
  });
}

/** How many live statuses may be in flight at once (each is a connection to a server). */
export const STATUS_CONCURRENCY = 4;

/**
 * Which rows may ask for their state now: the first `settled + limit` in a stable order, so at
 * most `limit` are in flight and the next starts as soon as one finishes.
 */
export function statusWindow(settled: number, total: number, limit = STATUS_CONCURRENCY): number {
  return Math.min(total, settled + limit);
}
