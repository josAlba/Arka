/**
 * "Guardar y probar": with a backend that only tests saved accesses (the real
 * one), testing a new server registers it first, keeps the editor open and
 * then tests the access of the saved server.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, MOCK_CAPABILITIES } from '@/lib/mock';
import { ServerEditor } from './ServerEditor';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function setup(testUnsavedAccess: boolean) {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const registerServer = vi.fn(async () => 'srv-1');
  const updateServer = vi.fn(async () => undefined);
  const testAccess = vi.fn(async () => ({ ok: true, latencyMs: 0 }));
  setBackend({ ...mock, capabilities: { ...MOCK_CAPABILITIES, testUnsavedAccess }, registerServer, updateServer, testAccess });
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <ServerEditor open onClose={onClose} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  fireEvent.change(screen.getByPlaceholderText(/web-01|nombre/i, { exact: false }), { target: { value: 'mac' } });
  return { registerServer, updateServer, testAccess, onClose };
}

function fillHostAndLocal() {
  const inputs = screen.getAllByRole('textbox');
  const host = inputs[1];
  if (!host) throw new Error('host field');
  fireEvent.change(host, { target: { value: 'localhost' } });
  fireEvent.click(screen.getByRole('button', { name: /^Local/ }));
}

describe('ServerEditor with a backend that tests saved accesses', () => {
  it('saves, keeps the dialog open and tests the saved server', async () => {
    const { registerServer, updateServer, testAccess, onClose } = setup(false);
    fillHostAndLocal();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Guardar y probar' }));
    });
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(registerServer).toHaveBeenCalledWith({ name: 'mac', host: 'localhost', accesses: [{ kind: 'local' }] });
    expect(testAccess).toHaveBeenCalledWith({ serverId: 'srv-1', host: 'localhost', access: { kind: 'local' } });
    expect(onClose).not.toHaveBeenCalled();
    // Saved and untouched: plain "Probar de nuevo"-style test, and the footer saves changes.
    expect(screen.queryByRole('button', { name: 'Guardar y probar' })).toBeNull();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Guardar cambios' }));
    });
    expect(onClose).toHaveBeenCalled();
    expect(registerServer).toHaveBeenCalledTimes(1);
    expect(updateServer).not.toHaveBeenCalled();
  });

  it('the mock tests the form as typed (no save)', async () => {
    const { registerServer, testAccess } = setup(true);
    fillHostAndLocal();
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Probar acceso' }));
    });
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(registerServer).not.toHaveBeenCalled();
    expect(testAccess).toHaveBeenCalledWith({ host: 'localhost', access: { kind: 'local' } });
  });
});
