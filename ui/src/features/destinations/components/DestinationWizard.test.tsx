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
    expect(alert.textContent).toContain('4 problemas');
    expect(alert.textContent).toContain('Escribe un nombre');
    expect(alert.textContent).toContain('Escribe el servidor');
    expect(alert.textContent).toContain('Escribe el usuario');
    expect(alert.textContent).toContain('Escribe la contraseña');
  });

  it('offers the SSH key login of a server in an SFTP destination', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor SFTP/ }));
    next();
    await screen.findByRole('heading', { name: 'Ubicación y acceso' });
    fireEvent.click(screen.getByRole('radio', { name: 'Clave privada' }));
    expect(screen.getByLabelText('Ruta de la clave privada')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Elegir…' })).toBeTruthy();
    expect(screen.getByText(/agente SSH/)).toBeTruthy();
  });

  it('can copy the SFTP access of an existing server', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor SFTP/ }));
    next();
    await screen.findByRole('heading', { name: 'Ubicación y acceso' });
    const select = (await screen.findByLabelText('Usar el acceso SFTP de…')) as HTMLSelectElement;
    const option = [...select.options].find((o) => o.value !== '');
    expect(option).toBeDefined();
    fireEvent.change(select, { target: { value: option?.value } });
    expect((screen.getByLabelText('Servidor') as HTMLInputElement).value).not.toBe('');
    expect((screen.getByLabelText('Usuario') as HTMLInputElement).value).not.toBe('');
  });

  it('implicit FTPS moves the port to 990', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor FTP/ }));
    next();
    await screen.findByRole('heading', { name: 'Ubicación y acceso' });
    fireEvent.click(screen.getByRole('radio', { name: 'FTPS implícito' }));
    expect((screen.getByLabelText('Puerto') as HTMLInputElement).value).toBe('990');
    fireEvent.click(screen.getByRole('radio', { name: 'FTPS explícito' }));
    expect((screen.getByLabelText('Puerto') as HTMLInputElement).value).toBe('21');
  });

  it('tests a remote destination on Next and browses it after trusting the key', async () => {
    setup();
    await screen.findByRole('heading', { name: '¿Dónde quieres guardar las copias?' });
    fireEvent.click(screen.getByRole('radio', { name: /Servidor SFTP/ }));
    next();
    await screen.findByRole('heading', { name: 'Ubicación y acceso' });
    fireEvent.change(screen.getByLabelText('Nombre del destino'), { target: { value: 'NAS' } });
    fireEvent.change(screen.getByLabelText('Servidor'), { target: { value: 'nas.local' } });
    fireEvent.change(screen.getByLabelText('Usuario'), { target: { value: 'arka' } });
    fireEvent.change(screen.getByLabelText('Contraseña'), { target: { value: 'x' } });
    fireEvent.change(screen.getByLabelText('Carpeta en el servidor'), { target: { value: '/backups' } });
    next();
    const tofu = await screen.findByRole('dialog', { name: /Primera conexión con nas.local/ });
    fireEvent.click(within(tofu).getByRole('button', { name: 'Confiar y probar' }));
    const browse = await screen.findByTestId('remote-browse', {}, { timeout: 3_000 });
    expect(await within(browse).findByText('2026', {}, { timeout: 3_000 })).toBeTruthy();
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
