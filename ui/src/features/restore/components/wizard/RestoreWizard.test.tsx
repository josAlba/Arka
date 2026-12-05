/**
 * The restore wizard against the mock backend: a preset from a resource opens on "Cuándo",
 * the steps validate live and the final request is what the user chose.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { StartRestoreDto } from '@/lib/contracts';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { RestoreWizard } from './RestoreWizard';

beforeAll(() => {
  // jsdom has no ResizeObserver (the timeline measures its width).
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

afterEach(() => {
  cleanup();
  setBackend(null);
});

function setup(preset: { serverId?: string; planIds?: string[] }) {
  const mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
  const startRestore = vi.fn(async (req: StartRestoreDto) => {
    void req;
    return 'rst-test';
  });
  setBackend({ ...mock, startRestore });
  const onStarted = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <RestoreWizard request={{ seq: 1, preset }} onStarted={onStarted} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { mock, startRestore, onStarted };
}

const next = () => fireEvent.click(screen.getByRole('button', { name: /Siguiente/ }));

describe('RestoreWizard accessibility', () => {
  it('moves the focus to the step title after Next', async () => {
    setup({ serverId: 'srv-web-01', planIds: ['plan-shop'] });
    await waitFor(() => expect(document.querySelectorAll('[data-lane]')).toHaveLength(1));
    next();
    const title = await screen.findByRole('heading', { name: '¿Dónde se restaura?' });
    await waitFor(() => expect(document.activeElement).toBe(title));
    expect(title.getAttribute('tabindex')).toBe('-1');
  });

  it('advances on Enter (the step is a form)', async () => {
    setup({ serverId: 'srv-web-01', planIds: ['plan-shop'] });
    await waitFor(() => expect(document.querySelectorAll('[data-lane]')).toHaveLength(1));
    next();
    const name = await screen.findByLabelText('Nombre de la BD nueva');
    await waitFor(() => expect(document.activeElement).not.toBeNull());
    fireEvent.submit(name.closest('form') as HTMLFormElement);
    expect(await screen.findByRole('heading', { name: 'Antes de escribir' })).toBeTruthy();
  });

  it('fits the minimum window: no fixed min-height and the footer stays in the layout', async () => {
    setup({ serverId: 'srv-web-01', planIds: ['plan-shop'] });
    const card = await screen.findByTestId('restore-wizard');
    expect(card.className).not.toMatch(/min-h-\[/);
    expect(within(card).getByRole('button', { name: /Siguiente/ })).toBeTruthy();
  });
});

describe('RestoreWizard', () => {
  it('from a resource: a new database, no confirmation, and the request it sends', async () => {
    const { startRestore, onStarted } = setup({ serverId: 'srv-web-01', planIds: ['plan-shop'] });
    // Opens on "Cuándo" with only the database lane.
    expect(await screen.findByRole('heading', { name: '¿A qué momento?' })).toBeTruthy();
    await waitFor(() => expect(document.querySelectorAll('[data-lane]')).toHaveLength(1));
    next();
    expect(await screen.findByRole('heading', { name: '¿Dónde se restaura?' })).toBeTruthy();
    // A new database by default: nothing existing is replaced.
    expect(screen.getByRole('radio', { name: /Crear una BD nueva/ }).getAttribute('aria-checked')).toBe('true');
    const name = await screen.findByLabelText<HTMLInputElement>('Nombre de la BD nueva');
    expect(name.value).toMatch(/^shop_restaurada_\d{8}$/);
    next();
    expect(await screen.findByText('No se reemplaza ninguna base de datos ni se sobrescriben ficheros en el servidor.')).toBeTruthy();
    next();
    const restore = await screen.findByRole('button', { name: 'Restaurar' });
    await waitFor(() => expect((restore as HTMLButtonElement).disabled).toBe(false), { timeout: 3_000 });
    expect(restore.getAttribute('data-destructive')).toBeNull();
    fireEvent.click(restore);
    await waitFor(() => expect(onStarted).toHaveBeenCalledWith('rst-test'));
    const req = startRestore.mock.calls[0]?.[0];
    expect(req?.safetyBackup).toBe(true);
    expect(req?.pointInTime).toBeUndefined();
    expect(req?.items).toHaveLength(1);
    expect(req?.items[0]?.target).toMatchObject({ kind: 'database', serverId: 'srv-web-01', mode: 'createNew' });
    const target = req?.items[0]?.target;
    expect(target?.kind === 'database' ? target.database : '').toMatch(/^shop_restaurada_\d{8}$/);
  });

  it('replacing needs the name typed before going on', async () => {
    setup({ serverId: 'srv-web-01', planIds: ['plan-shop'] });
    await screen.findByRole('heading', { name: '¿A qué momento?' });
    await waitFor(() => expect(document.querySelectorAll('[data-lane]')).toHaveLength(1));
    next();
    await screen.findByRole('heading', { name: '¿Dónde se restaura?' });
    fireEvent.click(screen.getByRole('radio', { name: /Reemplazar shop/ }));
    next();
    const field = await screen.findByLabelText('Escribe shop');
    next();
    expect((await screen.findByRole('alert')).textContent).toBe('Escribe el nombre de la BD o la ruta para confirmar lo que se reemplaza.');
    fireEvent.change(field, { target: { value: 'shop' } });
    next();
    expect(await screen.findByRole('heading', { name: 'Todo listo' })).toBeTruthy();
    const restore = await screen.findByRole('button', { name: 'Restaurar' });
    await waitFor(() => expect(restore.getAttribute('data-destructive')).toBe('true'), { timeout: 3_000 });
  });

  it('a whole server: one lane per resource, and the server change selects them all', async () => {
    setup({});
    fireEvent.click(await screen.findByRole('radio', { name: /web-01/ }));
    await waitFor(() => expect(screen.getByRole('radio', { name: /Todo el servidor/ }).getAttribute('aria-checked')).toBe('true'));
    next();
    await screen.findByRole('heading', { name: '¿A qué momento?' });
    await waitFor(() => expect(document.querySelectorAll('[data-lane]')).toHaveLength(2));
    expect(document.querySelectorAll('[data-used]')).toHaveLength(2);
  });
});
