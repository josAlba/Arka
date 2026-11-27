/**
 * Submitting the task wizard: one task per click burst, and the outcome of
 * "Crear y copiar ahora" is reported even though the wizard is already gone.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend, type Backend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useToasts } from '@/shell/toasts';
import { draftFromPlan } from '../../model/draft';
import { TaskWizard } from './TaskWizard';

afterEach(() => {
  cleanup();
  setBackend(null);
});
beforeEach(() => useToasts.setState({ toasts: [] }));

function setup(overrides: Partial<Backend>) {
  const mock = createMockBackend({ autoStart: false });
  const now = Date.now();
  const plans = mock.engine.listPlans(now);
  const servers = mock.engine.listServers();
  const base = plans.find((p) => p.id === 'plan-crm');
  if (!base) throw new Error('fixture');
  setBackend({ ...mock, ...overrides });
  const initial = { ...draftFromPlan(base), name: 'crm nueva', nameTouched: true };
  function Host() {
    const [open, setOpen] = useState(true);
    return open ? <TaskWizard initial={initial} initialStep="summary" servers={servers} plans={plans} onClose={() => setOpen(false)} /> : null;
  }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <Host />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('TaskWizard submit', () => {
  it('a double click creates the task once', async () => {
    const createPlan = vi.fn(() => new Promise<string>((r) => setTimeout(() => r('plan-new'), 50)));
    setup({ createPlan });
    const create = await screen.findByRole('button', { name: 'Crear' });
    fireEvent.click(create);
    fireEvent.click(create);
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(createPlan).toHaveBeenCalledTimes(1);
  });

  it('"Crear y copiar ahora" reports a copy that could not start after the wizard closed', async () => {
    const createPlan = vi.fn(async () => 'plan-new');
    const runPlanNow = vi.fn(() => new Promise<string>((_, reject) => setTimeout(() => reject(new Error('server offline')), 30)));
    setup({ createPlan, runPlanNow });
    await act(async () => {
      fireEvent.click(await screen.findByRole('button', { name: 'Crear y copiar ahora' }));
    });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await waitFor(() => expect(runPlanNow).toHaveBeenCalled());
    await waitFor(() => expect(useToasts.getState().toasts.some((t) => t.tone === 'err')).toBe(true));
  });
});
