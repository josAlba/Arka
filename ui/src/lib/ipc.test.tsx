/**
 * `useBackendEvents` + mutations over a backend that only invalidates what the
 * REAL backend invalidates (`invalidated_keys` in `crates/application`):
 * no `runOutcomes`, no `run`, no `settings`. The screens must not depend on the
 * mock's extra keys to stay fresh.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, render, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RunStateEvent } from './contracts';
import { setBackend, useBackendEvents, useRunDetail, useRunOutcomes, useSettings, useUpdateSettings, type Backend } from './ipc';
import { Emitter } from './mock/emitter';
import { createMockBackend } from './mock';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function fakeBackend(overrides: Partial<Backend> = {}) {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const runState = new Emitter<RunStateEvent>();
  const backend: Backend = {
    ...mock,
    onRunProgress: () => () => undefined,
    onRunState: (l) => runState.on(l),
    onServerHealth: () => () => undefined,
    onRepositoryStatus: () => () => undefined,
    // The real backend never sends `runOutcomes`, `run` or `settings`.
    onReadModelInvalidated: () => () => undefined,
    ...overrides,
  };
  setBackend(backend);
  return { backend, runState };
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
