/**
 * The Docker access in the server editor (ADR-010): the `root` warning, "Usar las
 * credenciales SFTP" (needs the SFTP access), its own SSH login and the monitoring mode.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, MOCK_CAPABILITIES } from '@/lib/mock';
import { toAccessInput, emptyAccess } from '../model/form';
import { validateServerForm } from '../model/validation';
import { ServerEditor } from './ServerEditor';

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

afterEach(() => {
  cleanup();
  setBackend(null);
});

function setup() {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const testAccess = vi.fn(async () => ({ ok: true, latencyMs: 3, serverVersion: 'Docker 27.3.1 · 4 contenedores' }));
  setBackend({ ...mock, capabilities: { ...MOCK_CAPABILITIES, testUnsavedAccess: true }, testAccess });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <ServerEditor open onClose={() => undefined} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  const [name, host] = screen.getAllByRole('textbox');
  if (!name || !host) throw new Error('fields');
  fireEvent.change(name, { target: { value: 'web-02' } });
  fireEvent.change(host, { target: { value: 'web02.lan' } });
  return { testAccess };
}

describe('Docker access', () => {
  it('warns that the socket equals root and reuses the SFTP credentials', async () => {
    const { testAccess } = setup();
    fireEvent.click(screen.getByRole('button', { name: /^Docker/ }));
    const section = screen.getByRole('region', { name: 'Docker' });
    expect(within(section).getByRole('note').textContent).toContain('root');
    // Without an SFTP access its credentials cannot be used.
    expect(within(section).getByText('Añade antes un acceso SFTP, o elige «SSH propio».')).toBeTruthy();
    expect((within(section).getByRole('button', { name: 'Probar acceso' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(section).getByRole('radio', { name: 'Siempre' }));
    fireEvent.click(within(section).getByRole('radio', { name: 'SSH propio' }));
    fireEvent.change(within(section).getByLabelText('Usuario', { exact: true }), { target: { value: 'docker' } });
    await act(async () => {
      fireEvent.click(within(section).getByRole('button', { name: 'Probar acceso' }));
    });
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(testAccess).toHaveBeenCalledWith({
      host: 'web02.lan',
      access: {
        kind: 'docker',
        via: 'ssh',
        port: 22,
        user: 'docker',
        auth: 'key',
        privateKeyPath: '~/.ssh/id_ed25519',
        socket: '/var/run/docker.sock',
        monitoring: 'always',
      },
    });
  });

  it('validates the dependency on SFTP and the socket path', () => {
    const docker = { ...emptyAccess('docker'), docker: { via: 'sftp' as const, socket: 'docker.sock', monitoring: 'onDemand' as const } };
    const errors = validateServerForm({ name: 'a', host: 'a.lan', accesses: [docker] }, [], 'create');
    expect(errors.access.docker).toEqual({ dockerSftp: 'missing', dockerSocket: 'invalid' });
    const ok = validateServerForm({ name: 'a', host: 'a.lan', accesses: [emptyAccess('sftp'), { ...docker, docker: { ...docker.docker, socket: '' } }] }, [], 'create');
    expect(ok.access.docker).toBeUndefined();
    expect(toAccessInput({ ...docker, docker: { ...docker.docker, socket: '' } })).toEqual({ kind: 'docker', via: 'sftp', socket: '/var/run/docker.sock', monitoring: 'onDemand' });
  });
});
