/** One `useTaskActions` serves every row: each command reports its own outcome. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useToasts } from '@/shell/toasts';
import { useTaskActions } from './useTaskActions';

afterEach(() => {
  cleanup();
  setBackend(null);
});
beforeEach(() => useToasts.setState({ toasts: [] }));

describe('useTaskActions', () => {
  it('reports the failure of a command even if another row ran one right after', async () => {
    const mock = createMockBackend({ autoStart: false });
    const plans = mock.engine.listPlans(Date.now());
    const [a, b] = plans;
    if (!a || !b) throw new Error('fixture');
    const setPlanEnabled = vi.fn((planId: string) =>
      planId === a.id ? new Promise<void>((_, reject) => setTimeout(() => reject(new Error('boom')), 20)) : Promise.resolve(),
    );
    setBackend({ ...mock, setPlanEnabled });
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
    const { result } = renderHook(() => useTaskActions(), { wrapper });
    act(() => {
      result.current.toggle(a, !a.enabled);
      result.current.toggle(b, !b.enabled);
    });
    await waitFor(() => expect(setPlanEnabled).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(useToasts.getState().toasts.map((t) => t.tone)).toContain('err'));
  });
});
