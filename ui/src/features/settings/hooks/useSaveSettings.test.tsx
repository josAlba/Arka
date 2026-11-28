/** Debounced settings saves must not be lost when the screen goes away. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, renderHook } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useSaveSettings } from './useSaveSettings';

afterEach(() => {
  cleanup();
  setBackend(null);
  vi.useRealTimers();
});

describe('useSaveSettings', () => {
  it('saves a pending debounced change when the settings screen unmounts', async () => {
    const updateSettings = vi.fn(async () => undefined);
    setBackend({ ...createMockBackend({ empty: true, autoStart: false }), updateSettings });
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
    const { result, unmount } = renderHook(() => useSaveSettings(), { wrapper });
    act(() => result.current.saveLater('global', { maxConcurrentRuns: 4 }));
    // The user leaves the screen before the debounce fires.
    unmount();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 500));
    });
    expect(updateSettings).toHaveBeenCalledWith({ maxConcurrentRuns: 4 });
  });
});
