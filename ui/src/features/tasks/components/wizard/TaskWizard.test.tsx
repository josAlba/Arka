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
import { draftFromPlan, type StepId, type WizardDraft } from '../../model/draft';
import { TaskWizard } from './TaskWizard';

// Radix measures switches and sliders; jsdom has no ResizeObserver.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

afterEach(() => {
  cleanup();
  setBackend(null);
});
beforeEach(() => useToasts.setState({ toasts: [] }));

interface SetupOptions {
  planId?: string;
  /** Change the draft before the wizard opens (a step with several problems, for instance). */
  editDraft?: (draft: WizardDraft) => WizardDraft;
}

function setup(overrides: Partial<Backend>, initialStep: StepId = 'summary', options: SetupOptions = {}) {
  const mock = createMockBackend({ autoStart: false });
  const now = Date.now();
  const plans = mock.engine.listPlans(now);
  const servers = mock.engine.listServers();
  const base = plans.find((p) => p.id === (options.planId ?? 'plan-crm'));
  if (!base) throw new Error('fixture');
  setBackend({ ...mock, ...overrides });
  const edited = { ...draftFromPlan(base), name: 'crm nueva', nameTouched: true };
  const initial = options.editDraft ? options.editDraft(edited) : edited;
  function Host() {
    const [open, setOpen] = useState(true);
    return open ? <TaskWizard initial={initial} initialStep={initialStep} servers={servers} plans={plans} onClose={() => setOpen(false)} /> : null;
  }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <Host />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('TaskWizard accessibility', () => {
  it('moves the focus to the step title after Next', async () => {
    setup({}, 'server');
    fireEvent.click(await screen.findByRole('button', { name: /Siguiente/ }));
    const title = await screen.findByRole('heading', { name: '¿Qué se copia?' });
    await waitFor(() => expect(document.activeElement).toBe(title));
    expect(title.getAttribute('tabindex')).toBe('-1');
  });

  it('advances on Enter (the step is a form)', async () => {
    setup({}, 'options');
    const name = await screen.findByLabelText('Nombre de la tarea');
    await act(async () => {
      fireEvent.submit(name.closest('form') as HTMLFormElement);
    });
    expect(await screen.findByRole('heading', { name: 'Todo listo' })).toBeTruthy();
  });

  it('shows every issue of the step, with the offending glob', async () => {
    setup({}, 'resource', { planId: 'plan-www', editDraft: (draft) => ({ ...draft, root: '', include: ['{a,b'] }) });
    await act(async () => {
      fireEvent.click(await screen.findByRole('button', { name: /Siguiente/ }));
    });
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('2 problemas');
    expect(alert.textContent).toContain('Elige la carpeta que se copia.');
    expect(alert.textContent).toContain('patrón mal escrito: {a,b');
  });
});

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
