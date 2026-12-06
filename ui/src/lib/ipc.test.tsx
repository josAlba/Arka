/**
 * `useBackendEvents` + mutations over a backend that only invalidates what the
 * REAL backend invalidates (`invalidated_keys` in `crates/application`):
 * no `runOutcomes`, no `run`, no `settings`. The screens must not depend on the
 * mock's extra keys to stay fresh.
 */
import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ActivityDto, ReadModelInvalidatedEvent, RunStateEvent } from './contracts';
import { invalidateReadModels, setBackend, useActivity, useBackendEvents, useRunDetail, useRunOutcomes, useSettings, useUpdateSettings, type Backend } from './ipc';
import { Emitter } from './mock/emitter';
import { createMockBackend } from './mock';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function fakeBackend(overrides: Partial<Backend> = {}) {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const runState = new Emitter<RunStateEvent>();
  const invalidated = new Emitter<ReadModelInvalidatedEvent>();
  const backend: Backend = {
    ...mock,
    onRunProgress: () => () => undefined,
    onRunState: (l) => runState.on(l),
    onServerHealth: () => () => undefined,
    onRepositoryStatus: () => () => undefined,
    onReadModelInvalidated: (l) => invalidated.on(l),
    ...overrides,
  };
  setBackend(backend);
  return { backend, runState, invalidated };
}

function wrapper(client: QueryClient) {
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

describe('useBackendEvents with the real invalidation keys', () => {
  it('refreshes the heatmap outcomes and the run detail when a run ends', async () => {
    const listRunOutcomes = vi.fn(async () => []);
    const getRunDetail = vi.fn(async () => ({ runId: 'run-1' }) as never);
    const { runState } = fakeBackend({ listRunOutcomes, getRunDetail });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    function Probe() {
      useBackendEvents();
      useRunOutcomes({ from: '2026-01-01T00:00:00.000Z' });
      useRunDetail('run-1');
      return null;
    }
    render(<Probe />, { wrapper: wrapper(client) });
    await waitFor(() => expect(listRunOutcomes).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(getRunDetail).toHaveBeenCalledTimes(1));
    act(() => runState.emit({ runId: 'run-1', planId: 'p', serverId: 's', state: 'succeeded' }));
    await waitFor(() => expect(listRunOutcomes).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(getRunDetail).toHaveBeenCalledTimes(2));
  });
});

describe('read-model invalidations', () => {
  it('refetches only active queries and never cancels the request in flight', () => {
    const client = new QueryClient();
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    invalidateReadModels(client, [['schematic'], ['plan', 'p']]);
    expect(invalidate).toHaveBeenNthCalledWith(
      1,
      { queryKey: ['schematic'], refetchType: 'active' },
      { cancelRefetch: false },
    );
    expect(invalidate).toHaveBeenNthCalledWith(
      2,
      { queryKey: ['plan', 'p'], refetchType: 'active' },
      { cancelRefetch: false },
    );
  });

  it('does not lose an invalidation that arrives while the query is fetching', async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let version = 0;
    const resolvers: (() => void)[] = [];
    const queryFn = vi.fn(() => {
      const seen = version;
      return new Promise<number>((resolve) => resolvers.push(() => resolve(seen)));
    });
    const { result } = renderHook(() => useQuery({ queryKey: ['schematic'], queryFn }), { wrapper: wrapper(client) });
    await waitFor(() => expect(queryFn).toHaveBeenCalledTimes(1));
    // The read model changes while the first request is in flight.
    version = 1;
    act(() => invalidateReadModels(client, [['schematic']]));
    act(() => resolvers.shift()?.());
    await waitFor(() => expect(queryFn).toHaveBeenCalledTimes(2));
    act(() => resolvers.shift()?.());
    await waitFor(() => expect(result.current.data).toBe(1));
  });
});

describe('useActivity', () => {
  it('appends the next page with the cursor of the previous one', async () => {
    const entry = (id: number, ts: string): ActivityDto => ({
      id, ts, category: 'system', level: 'info', message: `entrada ${id}`,
    });
    const first = { items: [entry(3, '2026-11-28T19:40:23Z'), entry(2, '2026-11-28T19:40:23Z')], hasMore: true, nextCursor: { ts: '2026-11-28T19:40:23Z', id: 2 } };
    const second = { items: [entry(1, '2026-11-28T19:40:22Z')], hasMore: false };
    const listActivity = vi.fn(async (_filter, cursor: unknown) => (cursor ? second : first));
    fakeBackend({ listActivity });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { result } = renderHook(() => useActivity({}), { wrapper: wrapper(client) });
    await waitFor(() => expect(result.current.data?.pages).toHaveLength(1));
    await act(async () => {
      await result.current.fetchNextPage();
    });
    await waitFor(() => expect(result.current.data?.pages).toHaveLength(2));
    expect(listActivity.mock.calls.map(([, cursor]) => cursor)).toEqual([null, first.nextCursor]);
    expect(result.current.data?.pages.flatMap((page) => page.items).map((a) => a.id)).toEqual([3, 2, 1]);
    expect(result.current.hasNextPage).toBe(false);
  });
});

describe('useUpdateSettings', () => {
  it('refreshes the settings it changed (the backend sends no invalidation for them)', async () => {
    let launchAtLogin = false;
    const mock = createMockBackend({ empty: true, autoStart: false });
    const base = await mock.engine.settings();
    fakeBackend({
      getSettings: async () => ({ ...base, launchAtLogin }),
      updateSettings: async (patch) => {
        if (patch.launchAtLogin !== undefined) launchAtLogin = patch.launchAtLogin;
      },
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    let save: ((v: boolean) => void) | undefined;
    let shown: boolean | undefined;
    function Probe() {
      useBackendEvents();
      const settings = useSettings();
      const update = useUpdateSettings();
      shown = settings.data?.launchAtLogin;
      save = (v) => update.mutate({ launchAtLogin: v });
      return null;
    }
    render(<Probe />, { wrapper: wrapper(client) });
    await waitFor(() => expect(shown).toBe(false));
    act(() => save?.(true));
    await waitFor(() => expect(shown).toBe(true));
  });
});
