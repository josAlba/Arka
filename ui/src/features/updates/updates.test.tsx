/** Updates (SDD §16.3): the notice, and Ajustes → Actualizaciones against the mock. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { UpdateStatusDto } from '@/lib/contracts-updates';
import { setBackend, useBackendEvents } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { UpdatePill } from './components/UpdatePill';
import { UpdatesSection } from './components/UpdatesSection';
import { updateActions, updateNotice } from './model';

const STATUS: UpdateStatusDto = {
  currentVersion: '0.6.0',
  phase: 'available',
  available: { version: '0.7.0', publishedAt: null },
  downloadedBytes: 0,
  totalBytes: null,
  lastCheckedAt: null,
  error: null,
  automatic: false,
  support: 'yes',
};

afterEach(() => {
  cleanup();
  setBackend(null);
});

function View() {
  useBackendEvents();
  return (
    <>
      <UpdatePill />
      <UpdatesSection />
    </>
  );
}

function setup(update: 'none' | 'available' | 'error', patch: Partial<UpdateStatusDto> = {}) {
  const mock = createMockBackend({ autoStart: false, calm: true, update });
  mock.updates.status = { ...mock.updates.status, ...patch };
  setBackend(mock);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <View />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return mock;
}

describe('updates · model', () => {
  it('says something only with a newer version', () => {
    expect(updateNotice(undefined)).toBeNull();
    expect(updateNotice({ ...STATUS, available: null, phase: 'upToDate' })).toBeNull();
    expect(updateNotice(STATUS)).toEqual({ key: 'available', version: '0.7.0' });
    expect(updateNotice({ ...STATUS, phase: 'checking' })).toEqual({ key: 'available', version: '0.7.0' });
    expect(updateNotice({ ...STATUS, phase: 'downloading', downloadedBytes: 5, totalBytes: 10 })).toEqual({ key: 'downloading', fraction: 0.5 });
  });

  it('offers what can be done in each phase', () => {
    expect(updateActions(STATUS)).toEqual({ check: true, install: true, cancel: false });
    expect(updateActions({ ...STATUS, support: 'development' }).install).toBe(false);
    expect(updateActions({ ...STATUS, phase: 'waiting' })).toEqual({ check: false, install: false, cancel: true });
    expect(updateActions({ ...STATUS, phase: 'installing' })).toEqual({ check: false, install: false, cancel: false });
  });
});

describe('updates · views', () => {
  it('up to date: no notice, and it can check again', async () => {
    const mock = setup('none');
    expect((await screen.findByTestId('update-status')).textContent).toMatch(/Tienes la última versión\. Comprobado hace 2 h/);
    expect(screen.queryByTestId('update-pill')).toBeNull();
    const check = vi.spyOn(mock, 'checkForUpdates');
    fireEvent.click(screen.getByRole('button', { name: 'Buscar actualizaciones' }));
    await waitFor(() => expect(check).toHaveBeenCalled());
    mock.stop();
  });

  it('downloads, can be cancelled and offers it again', async () => {
    const mock = setup('available');
    expect((await screen.findByTestId('update-pill')).textContent).toContain('Arka 0.7.0 disponible');
    fireEvent.click(screen.getByRole('button', { name: 'Actualizar y reiniciar' }));
    expect(await screen.findByRole('progressbar', { name: 'Descarga de la actualización' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Cancelar' }));
    expect(await screen.findByRole('button', { name: 'Actualizar y reiniciar' })).toBeTruthy();
    mock.stop();
  });

  it('says why a check failed and why nothing was installed', async () => {
    const mock = setup('error');
    expect((await screen.findByTestId('update-error')).textContent).toMatch(/Revisa la conexión/);
    act(() => mock.updates.changed.emit({ ...STATUS, error: { kind: 'signature', details: 'x' } }));
    expect((await screen.findByTestId('update-error')).textContent).toMatch(/No se ha instalado nada/);
    mock.stop();
  });

  it('stores the preference; a system package cannot update alone', async () => {
    const mock = setup('none');
    fireEvent.click(await screen.findByRole('switch', { name: 'Instalar siempre automáticamente' }));
    await waitFor(() => expect(mock.updates.status.automatic).toBe(true));
    act(() => mock.updates.changed.emit({ ...STATUS, support: 'asksPassword', automatic: true }));
    await waitFor(() => expect(screen.getByRole('switch').hasAttribute('disabled')).toBe(true));
    expect(screen.getByRole('switch').getAttribute('aria-checked')).toBe('false');
    mock.stop();
  });
});
