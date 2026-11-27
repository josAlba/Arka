/**
 * Hooks of the data explorer (SDD §14.13) over the `Backend` port (`lib/ipc.ts`): queries are
 * react-query hooks, commands are mutations, and `explorer://progress` feeds a small zustand
 * store (ephemeral live state) and refetches the session when a conversion ends.
 */
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { create } from 'zustand';
import type {
  ExplorerCellRequestDto,
  ExplorerFilterDto,
  ExplorerProgressDto,
  ExplorerRowDto,
  ExplorerRowsDto,
  ExplorerSortDto,
  ExportResultRequestDto,
  OpenExplorerDto,
  RunQueryRequestDto,
} from './contracts-explorer';
import { getBackend } from './ipc';

export const explorerKeys = {
  preview: (versionId: string) => ['explorerPreview', versionId] as const,
  session: (explorerId: string) => ['explorer', explorerId] as const,
  rows: (explorerId: string, table: string, sort: ExplorerSortDto[], filters: ExplorerFilterDto[]) =>
    ['explorerRows', explorerId, table, sort, filters] as const,
  cell: (req: ExplorerCellRequestDto) => ['explorerCell', req] as const,
};

/** Rows of a block of the sheet (pagination by blocks). */
export const ROW_BLOCK = 200;

// --- Live progress ---------------------------------------------------------------------------

interface ExplorerLive {
  progress: Record<string, ExplorerProgressDto>;
  apply(samples: ExplorerProgressDto[]): void;
  forget(explorerId: string): void;
}

export const useExplorerLive = create<ExplorerLive>((set) => ({
  progress: {},
  apply: (samples) =>
    set((s) => {
      const progress = { ...s.progress };
      for (const p of samples) progress[p.explorerId] = p;
      return { progress };
    }),
  forget: (explorerId) =>
    set((s) => {
      const progress = { ...s.progress };
      delete progress[explorerId];
      return { progress };
    }),
}));

const TERMINAL = new Set<ExplorerProgressDto['state']>(['ready', 'failed', 'cancelled']);

/** Subscribes to `explorer://progress` (mount once, in the explorer host). */
export function useExplorerEvents(): void {
  const queryClient = useQueryClient();
  useEffect(
    () =>
      getBackend().onExplorerProgress((samples) => {
        useExplorerLive.getState().apply(samples);
        for (const p of samples) if (TERMINAL.has(p.state)) void queryClient.invalidateQueries({ queryKey: explorerKeys.session(p.explorerId) });
      }),
    [queryClient],
  );
}

// --- Queries -----------------------------------------------------------------------------------

export function useExplorerPreview(versionId: string | null) {
  return useQuery({
    queryKey: explorerKeys.preview(versionId ?? ''),
    queryFn: () => getBackend().previewDataExplorer(versionId ?? ''),
    enabled: versionId !== null,
    staleTime: 15_000,
    retry: false,
  });
}

export function useExplorerSession(explorerId: string | null) {
  return useQuery({
    queryKey: explorerKeys.session(explorerId ?? ''),
    queryFn: () => getBackend().getDataExplorer(explorerId ?? ''),
    enabled: explorerId !== null,
    staleTime: Infinity,
    retry: false,
  });
}

/** A whole cell for the inspector (`null`: nothing selected or not a table cell). */
export function useExplorerCell(req: ExplorerCellRequestDto | null) {
  return useQuery({
    queryKey: explorerKeys.cell(req ?? { explorerId: '', table: '', rowid: '', column: '' }),
    queryFn: () => getBackend().getExplorerCell(req ?? { explorerId: '', table: '', rowid: '', column: '' }),
    enabled: req !== null,
    staleTime: Infinity,
    retry: false,
  });
}

function fetchBlock(
  queryClient: QueryClient,
  explorerId: string,
  table: string,
  sort: ExplorerSortDto[],
  filters: ExplorerFilterDto[],
  block: number,
): Promise<ExplorerRowsDto> {
  return queryClient.fetchQuery({
    queryKey: [...explorerKeys.rows(explorerId, table, sort, filters), block],
    queryFn: () => getBackend().browseExplorerTable({ explorerId, table, sort, filters, offset: block * ROW_BLOCK, limit: ROW_BLOCK }),
    staleTime: Infinity,
  });
}

export interface RowBlocks {
  /** Rows that match (`undefined` until the first block arrives). */
  total: number | undefined;
  columns: ExplorerRowsDto['columns'];
  /** A loaded row, or `undefined` while its block is on its way. */
  row(index: number): ExplorerRowDto | undefined;
  /** Asks for the blocks of `[start, end]` (the visible rows of the virtual sheet). */
  ensure(start: number, end: number): void;
  loading: boolean;
  error: unknown;
}

/**
 * The rows of a table in blocks of {@link ROW_BLOCK}: only the blocks the virtual sheet shows
 * are fetched (and cached by react-query); changing the sort or the filters starts over.
 */
export function useRowBlocks(explorerId: string | null, table: string | null, sort: ExplorerSortDto[], filters: ExplorerFilterDto[]): RowBlocks {
  const queryClient = useQueryClient();
  const [state, setState] = useState<{ key: string; blocks: Map<number, ExplorerRowDto[]>; total?: number; columns: ExplorerRowsDto['columns']; error?: unknown }>({
    key: '',
    blocks: new Map(),
    columns: [],
  });
  const key = JSON.stringify([explorerId, table, sort, filters]);
  const pending = useRef(new Set<string>());

  const load = useCallback(
    (block: number) => {
      if (!explorerId || !table) return;
      const tag = `${key}#${block}`;
      if (pending.current.has(tag)) return;
      pending.current.add(tag);
      fetchBlock(queryClient, explorerId, table, sort, filters, block).then(
        (page) =>
          setState((s) => {
            const base = s.key === key ? s : { key, blocks: new Map<number, ExplorerRowDto[]>(), columns: [] };
            const blocks = new Map(base.blocks);
            blocks.set(block, page.rows);
            return { key, blocks, total: page.total, columns: page.columns };
          }),
        (error: unknown) => {
          pending.current.delete(tag);
          setState((s) => ({ ...(s.key === key ? s : { key, blocks: new Map(), columns: [] }), error }));
        },
      );
    },
    // `key` covers explorerId, table, sort and filters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [key, queryClient],
  );

  useEffect(() => {
    pending.current.clear();
    load(0);
  }, [load]);

  const current = state.key === key ? state : undefined;
  return useMemo<RowBlocks>(
    () => ({
      total: current?.total,
      columns: current?.columns ?? [],
      row: (index) => current?.blocks.get(Math.floor(index / ROW_BLOCK))?.[index % ROW_BLOCK],
      ensure: (start, end) => {
        const last = current?.total === undefined ? 0 : Math.max(0, Math.ceil(current.total / ROW_BLOCK) - 1);
        for (let b = Math.floor(Math.max(0, start) / ROW_BLOCK); b <= Math.min(last, Math.floor(Math.max(0, end) / ROW_BLOCK)); b++) {
          if (!current?.blocks.has(b)) load(b);
        }
      },
      loading: current?.total === undefined && !current?.error,
      error: current?.error,
    }),
    [current, load],
  );
}

// --- Commands ----------------------------------------------------------------------------------

export function useOpenExplorer() {
  return useMutation({ mutationFn: (req: OpenExplorerDto) => getBackend().openDataExplorer(req) });
}

export function useCloseExplorer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (explorerId: string) => getBackend().closeDataExplorer(explorerId),
    onSettled: (_r, _e, explorerId) => {
      useExplorerLive.getState().forget(explorerId);
      queryClient.removeQueries({ queryKey: explorerKeys.session(explorerId) });
      queryClient.removeQueries({ queryKey: ['explorerRows', explorerId] });
      void queryClient.invalidateQueries({ queryKey: ['explorerPreview'] });
    },
  });
}

export function useRunExplorerQuery() {
  return useMutation({ mutationFn: (req: RunQueryRequestDto) => getBackend().runExplorerQuery(req) });
}

export function useStopExplorerQuery() {
  return useMutation({ mutationFn: ({ explorerId, queryId }: { explorerId: string; queryId: string }) => getBackend().stopExplorerQuery(explorerId, queryId) });
}

export function useExportExplorerResult() {
  return useMutation({ mutationFn: (req: ExportResultRequestDto) => getBackend().exportExplorerResult(req) });
}

/** The newest available version of a task (⌘K "Explorar datos de …"), `null` if none. */
export async function latestAvailableVersion(planId: string): Promise<string | null> {
  const page = await getBackend().listVersions({ planIds: [planId], statuses: ['available'] }, { offset: 0, limit: 1 });
  return page.items[0]?.id ?? null;
}
