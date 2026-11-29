/**
 * Data of the Bases de datos tab: `ListDatabases` (under `['plans', …]`, so every task change
 * refreshes it) and the live list of each access (`BrowseSource`, shared with the task wizard's
 * cache), asked lazily with at most `LIVE_CONCURRENCY` connections at once.
 */
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import type { BrowseRequestDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { getBackend, queryKeys, usePlans, useSchematic, useServers } from '@/lib/ipc';
import type { DatabasePreset } from '@/features/tasks/store';
import { LIVE_CONCURRENCY, accessKey, buildRows, type AccessLive, type DbRow, type DbRowServer } from './model/table';

export function useDatabaseList() {
  return useQuery({ queryKey: ['plans', 'databases'], queryFn: () => getBackend().listDatabases(), staleTime: 15_000 });
}

export function useDatabaseRows() {
  const { t } = useTranslation();
  const list = useDatabaseList();
  const { data: schematic } = useSchematic();
  const queryClient = useQueryClient();
  const requests: BrowseRequestDto[] = useMemo(() => (list.data?.accesses ?? []).map((a) => ({ serverId: a.serverId, access: a.access })), [list.data]);
  const settled = requests.filter((r) => {
    const s = queryClient.getQueryState(queryKeys.browse(r))?.status;
    return s === 'success' || s === 'error';
  }).length;
  const window = Math.min(requests.length, settled + LIVE_CONCURRENCY);
  const live = useQueries({
    queries: requests.map((r, i) => ({
      queryKey: queryKeys.browse(r),
      queryFn: () => getBackend().browseSource(r),
      enabled: i < window,
      staleTime: 60_000,
      retry: false,
    })),
  });
  const rows = useMemo(() => {
    if (!list.data) return [];
    const states = new Map<string, AccessLive>();
    requests.forEach((r, i) => {
      const q = live[i];
      const state: AccessLive =
        q?.data?.kind === 'databases'
          ? { kind: 'ok', databases: q.data.databases, ...(q.data.engineVersion ? { engineVersion: q.data.engineVersion } : {}) }
          : q?.isError
            ? { kind: 'error', message: errorText(t, q.error) }
            : { kind: 'loading' };
      states.set(accessKey(r.serverId, r.access), state);
    });
    const servers = new Map<string, DbRowServer>(
      (schematic?.servers ?? []).map((s) => [s.id, { id: s.id, name: s.name, identity: s.identity, ...(s.groupId ? { groupId: s.groupId } : {}) }]),
    );
    return buildRows(list.data, states, servers);
  }, [list.data, requests, live, schematic, t]);
  return { list, rows };
}

const DB_SERVER_ACCESSES = ['mysql', 'postgres', 'mongo', 'redis'] as const;

/** The Bases de datos tab shows when some server has a database access or a task copies a database in a container or a SQLite file. */
export function useDatabasesVisible(): boolean {
  const { data: servers } = useServers();
  const { data: plans } = usePlans();
  return (
    (servers ?? []).some((s) => DB_SERVER_ACCESSES.some((a) => s.accesses.includes(a))) ||
    (plans ?? []).some((p) => p.source.kind === 'database' && (p.source.container !== undefined || p.source.file !== undefined))
  );
}

/**
 * The detail route: `#/databases/<serverId>/<access>/<database>[@<container>]`. The database (a
 * SQLite file: its path) is one encoded segment, so a path keeps its slashes.
 */
export function databaseParam(serverId: string, access: string, database: string, container?: string): string {
  return `${serverId}/${access}/${encodeURIComponent(database)}${container ? `@${container}` : ''}`;
}

export function parseDatabaseParam(param: string): { serverId: string; access: string; database: string; container?: string } | null {
  const [serverId, access, ...rest] = param.split('/');
  const tail = rest.join('/');
  if (!serverId || !access || !tail) return null;
  const at = access === 'docker' ? tail.lastIndexOf('@') : -1;
  const raw = at > 0 ? tail.slice(0, at) : tail;
  let database: string;
  try {
    database = decodeURIComponent(raw);
  } catch {
    return null;
  }
  return at > 0 ? { serverId, access, database, container: tail.slice(at + 1) } : { serverId, access, database };
}

/** What «Crear tarea» preselects in the task wizard: the engine of the row, or its SQLite file. */
export function createPreset(row: Pick<DbRow, 'access' | 'database' | 'path'>): DatabasePreset {
  if (row.path) return { database: row.database, sqlitePath: row.path };
  return row.access === 'docker' || row.access === 'local' || row.access === 'sftp' ? { database: row.database } : { database: row.database, access: row.access };
}
