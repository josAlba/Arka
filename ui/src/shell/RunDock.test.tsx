/** The dock's cancel button reports a cancel the backend rejected. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { useLiveStore } from '@/lib/live-store';
import { createMockBackend } from '@/lib/mock';
import { RunDock } from './RunDock';
import { useToasts } from './toasts';

if (!('ResizeObserver' in window)) {
  Object.defineProperty(window, 'ResizeObserver', {
    value: class {
      observe() {}
      disconnect() {}
    },
  });
}

afterEach(() => {
  cleanup();
  setBackend(null);
  useLiveStore.setState({ progressByPlan: {}, cancelling: {} });
});
beforeEach(() => useToasts.setState({ toasts: [] }));

describe('RunDock', () => {
  it('shows an error when cancelling a run fails', async () => {
    const mock = createMockBackend({ autoStart: false });
    const cancelRun = vi.fn(async () => {
      throw new Error('run is not active');
    });
    setBackend({ ...mock, cancelRun });
    useLiveStore.setState({
      progressByPlan: {
        'plan-crm': { runId: 'run-x', planId: 'plan-crm', serverId: 'srv-crm-db', phase: 'extracting', retryAttempt: 2, bytesDone: 1, bytesTotal: 10, itemsDone: 0, throughputBps: 1 },
      },
    });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <TooltipProvider>
          <RunDock />
        </TooltipProvider>
      </QueryClientProvider>,
    );
    const button = await screen.findByRole('button', { name: /Cancelar copia de/ });
    expect(screen.getByText('Reintento · intento 2')).toBeTruthy();
    await act(async () => {
      fireEvent.click(button);
    });
    await waitFor(() => expect(cancelRun).toHaveBeenCalledWith('run-x'));
    await waitFor(() => expect(useToasts.getState().toasts.some((t) => t.tone === 'err')).toBe(true));
  });
});
