/**
 * The destination wizard: every problem of a step is shown in the footer and closing with a
 * changed form asks before discarding it.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useDestinationsUi } from '../store';
import { DestinationWizard } from './DestinationWizard';

afterEach(() => {
  cleanup();
  setBackend(null);
  useDestinationsUi.setState({ wizardOpen: false, wizardVolume: null, detailId: null, transferFrom: null, recoveryOpen: false });
});

function setup() {
  const mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
  setBackend(mock);
  useDestinationsUi.setState({ wizardOpen: true, wizardVolume: null });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <DestinationWizard />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

const next = () => fireEvent.click(screen.getByRole('button', { name: /Siguiente/ }));

describe('DestinationWizard', () => {
  it('shows every issue of the location step in the footer', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor SFTP/ }));
    next();
    await screen.findByRole('heading', { name: 'Ubicación y acceso' });
    next();
    const footer = screen.getByTestId('destination-wizard-footer');
    const alert = await within(footer).findByRole('alert');
    expect(alert.textContent).toContain('3 problemas');
    expect(alert.textContent).toContain('Escribe un nombre');
    expect(alert.textContent).toContain('Escribe el servidor');
    expect(alert.textContent).toContain('Escribe el usuario');
  });

  it('asks before discarding a changed destination', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor SFTP/ }));
    fireEvent.click(screen.getByRole('button', { name: 'Cerrar' }));
    const discard = await screen.findByRole('dialog', { name: '¿Descartar los cambios?' });
    expect(useDestinationsUi.getState().wizardOpen).toBe(true);
    fireEvent.click(within(discard).getByRole('button', { name: 'Descartar' }));
    await waitFor(() => expect(useDestinationsUi.getState().wizardOpen).toBe(false));
  });
});
