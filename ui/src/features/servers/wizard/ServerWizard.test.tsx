/**
 * The server wizard against the mock backend: the steps of an access, what reaches
 * `RegisterServer`, `UpdateServer` and `TestAccess`, the SFTP ↔ tunnel reuse, Enter to go on,
 * and the question before discarding.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { ServerInputDto } from '@/lib/contracts';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, MOCK_CAPABILITIES } from '@/lib/mock';
import { ServerWizard } from './ServerWizard';

// Radix measures the switch thumb; jsdom has no ResizeObserver.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

afterEach(() => {
  cleanup();
  setBackend(null);
});

function setup(testUnsavedAccess = true) {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const registerServer = vi.fn<(input: ServerInputDto) => Promise<string>>(async () => 'srv-1');
  const updateServer = vi.fn<(serverId: string, input: ServerInputDto) => Promise<void>>(async () => undefined);
  const testAccess = vi.fn(async () => ({ ok: true, latencyMs: 3 }));
  setBackend({ ...mock, capabilities: { ...MOCK_CAPABILITIES, testUnsavedAccess }, registerServer, updateServer, testAccess });
  const onClose = vi.fn();
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <ServerWizard start={{ at: 'server' }} onClose={onClose} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { registerServer, updateServer, testAccess, onClose };
}

const wizard = () => screen.getByTestId('server-wizard');
const field = (label: string) => within(wizard()).getByLabelText(label, { exact: true });
const type = (label: string, value: string) => fireEvent.change(field(label), { target: { value } });
const click = (name: string | RegExp) => fireEvent.click(within(wizard()).getByRole('button', { name }));
/** "Siguiente" (or another button) and the step it leads to. */
async function go(button: string, title: string) {
  await act(async () => click(button));
  await expectStep(title);
}
const titles = () => [...wizard().querySelectorAll('[data-step-title]')].map((h) => h.textContent);
/** The step shown now (waits for the slide between steps). */
const expectStep = (title: string) => waitFor(() => expect(titles()).toEqual([title]));

async function createServer(name = 'web-01', host = 'web01.lan') {
  type('Alias', name);
  type('Host', host);
  await go('Siguiente', '¿Qué quieres configurar?');
}

async function choose(card: string) {
  await waitFor(() => expect(within(wizard()).getByRole('button', { name: new RegExp(`^${card}`) })).toBeTruthy());
  await act(async () => {
    fireEvent.click(within(wizard()).getByRole('button', { name: new RegExp(`^${card}`) }));
  });
  await waitFor(() => expect(titles()[0]?.startsWith(card)).toBe(true));
}

describe('server wizard', () => {
  it('server → SFTP → MySQL through the SFTP access: what is saved and tested', async () => {
    const { registerServer, updateServer, testAccess, onClose } = setup();
    await createServer();
    await choose('SFTP / SSH');
    await expectStep('SFTP / SSH · Cómo entra Arka');
    expect((field('Puerto') as HTMLInputElement).value).toBe('22');
    type('Usuario', 'deploy');
    await go('Siguiente', 'SFTP / SSH · Saltar por un bastión');
    await go('Siguiente', 'SFTP / SSH · Prueba la conexión');
    await act(async () => click('Probar'));
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(testAccess).toHaveBeenLastCalledWith({
      host: 'web01.lan',
      access: { kind: 'sftp', port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
    });
    // The mock tests the access as typed: nothing is saved until it is accepted.
    expect(registerServer).not.toHaveBeenCalled();
    await act(async () => click('Guardar acceso'));
    await waitFor(() => expect(registerServer).toHaveBeenCalledTimes(1));
    expect(registerServer).toHaveBeenCalledWith({
      name: 'web-01',
      host: 'web01.lan',
      groupId: null,
      accesses: [{ kind: 'sftp', port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' }],
    });
    await expectStep('Accesos de web-01');

    await go('Añadir otro acceso', '¿Qué quieres configurar?');
    await choose('MySQL / MariaDB');
    await expectStep('MySQL / MariaDB · Cómo llegar a la base de datos');
    expect(within(wizard()).getByRole('radio', { name: 'Este mismo servidor' }).getAttribute('aria-checked')).toBe('true');
    await go('Siguiente', 'MySQL / MariaDB · Inicio de sesión SSH');
    expect(within(wizard()).getByRole('switch', { name: 'Usar el acceso SFTP de este servidor' }).getAttribute('aria-checked')).toBe('true');
    expect(within(wizard()).queryByLabelText('Usuario SSH')).toBeNull();
    await go('Siguiente', 'MySQL / MariaDB · Usuario de la base de datos');
    // Required fields say what to do once the user tries to go on.
    await act(async () => click('Siguiente'));
    expect(within(wizard()).getByText('Indica el usuario')).toBeTruthy();
    type('Usuario', 'backup');
    type('Contraseña', 'pw');
    await go('Siguiente', 'MySQL / MariaDB · Prueba la conexión');
    await act(async () => click('Probar'));
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(2));
    expect(testAccess).toHaveBeenLastCalledWith(
      expect.objectContaining({
        serverId: 'srv-1',
        sftp: { port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
        access: { kind: 'mysql', port: 3306, user: 'backup', tls: 'preferred', password: 'pw', tunnel: { via: 'server', credentials: 'sftp' } },
      }),
    );
    await go('Guardar acceso', 'Accesos de web-01');
    expect(updateServer).toHaveBeenCalledTimes(1);
    expect(updateServer.mock.calls[0]).toEqual([
      'srv-1',
      expect.objectContaining({ accesses: [expect.objectContaining({ kind: 'sftp' }), expect.objectContaining({ kind: 'mysql' })] }),
    ]);
    expect(within(screen.getByTestId('wizard-accesses')).getAllByRole('listitem')).toHaveLength(2);
    await act(async () => click('Finalizar'));
    expect(onClose).toHaveBeenCalled();
  });

  it('without SFTP, the SSH login of the tunnel is saved as the SFTP access', async () => {
    const { registerServer } = setup();
    await createServer('db-01', 'db01.lan');
    await choose('PostgreSQL');
    fireEvent.click(within(wizard()).getByRole('radio', { name: 'Este mismo servidor' }));
    await go('Siguiente', 'PostgreSQL · Inicio de sesión SSH');
    expect(within(wizard()).getByRole('switch', { name: 'Guardarlo también como acceso SFTP del servidor' }).getAttribute('aria-checked')).toBe('true');
    type('Usuario SSH', 'deploy');
    await go('Siguiente', 'PostgreSQL · Usuario de la base de datos');
    type('Usuario', 'backup');
    type('Contraseña', 'pw');
    await go('Siguiente', 'PostgreSQL · Prueba la conexión');
    await act(async () => click('Guardar sin probar'));
    await waitFor(() => expect(registerServer).toHaveBeenCalledTimes(1));
    expect(registerServer.mock.calls[0]?.[0]).toMatchObject({
      accesses: [
        { kind: 'sftp', port: 22, user: 'deploy', auth: 'key' },
        { kind: 'postgres', user: 'backup', tunnel: { via: 'server', credentials: 'sftp' } },
      ],
    });
  });

  it('a backend that tests saved accesses: "Guardar y probar" registers first, then tests the saved server', async () => {
    const { registerServer, testAccess } = setup(false);
    await createServer('mac', 'localhost');
    await choose('Carpeta de este equipo');
    await go('Siguiente', 'Carpeta de este equipo · Prueba la conexión');
    await act(async () => click('Guardar y probar'));
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(registerServer).toHaveBeenCalledWith({ name: 'mac', host: 'localhost', groupId: null, accesses: [{ kind: 'local' }] });
    expect(testAccess).toHaveBeenCalledWith({ serverId: 'srv-1', host: 'localhost', access: { kind: 'local' } });
  });

  it('Enter goes on, and closing with something typed asks first', async () => {
    const { onClose } = setup();
    type('Alias', 'web-02');
    type('Host', 'web02.lan');
    await act(async () => {
      fireEvent.submit(field('Host').closest('form') as HTMLFormElement);
    });
    await expectStep('¿Qué quieres configurar?');
    click('Cerrar el asistente');
    expect(await screen.findByRole('dialog', { name: '¿Descartar los cambios?' })).toBeTruthy();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Descartar' }));
    expect(onClose).toHaveBeenCalled();
  });

  it('SFTP: an optional bastion carries its own login to the test', async () => {
    const { testAccess } = setup();
    await createServer();
    await choose('SFTP / SSH');
    type('Usuario', 'deploy');
    await go('Siguiente', 'SFTP / SSH · Saltar por un bastión');
    fireEvent.click(within(wizard()).getByRole('switch', { name: 'Saltar por un bastión' }));
    type('Bastión SSH', 'bastion.lan');
    type('Usuario en el bastión', 'jump');
    await go('Siguiente', 'SFTP / SSH · Prueba la conexión');
    await act(async () => click('Probar'));
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(testAccess).toHaveBeenLastCalledWith({
      host: 'web01.lan',
      access: {
        kind: 'sftp',
        port: 22,
        user: 'deploy',
        auth: 'key',
        privateKeyPath: '~/.ssh/id_ed25519',
        jump: { host: 'bastion.lan', port: 22, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
      },
    });
  });

  it('going back keeps what was typed, also in another access', async () => {
    setup();
    await createServer();
    await choose('FTP / FTPS');
    type('Usuario', 'ana');
    await go('Atrás', '¿Qué quieres configurar?');
    await choose('SFTP / SSH');
    await go('Atrás', '¿Qué quieres configurar?');
    await choose('FTP / FTPS');
    expect((field('Usuario') as HTMLInputElement).value).toBe('ana');
  });

  it('FTP: plain FTP warns, implicit TLS moves the port to 990', async () => {
    setup();
    await createServer();
    await choose('FTP / FTPS');
    type('Usuario', 'ana');
    type('Contraseña', 'pw');
    await go('Siguiente', 'FTP / FTPS · Cifrado de la conexión');
    expect(within(wizard()).queryByRole('note')).toBeNull();
    fireEvent.click(within(wizard()).getByRole('radio', { name: 'FTP sin cifrar' }));
    expect(within(wizard()).getByRole('note').textContent).toContain('Sin cifrar');
    fireEvent.click(within(wizard()).getByRole('radio', { name: 'FTPS implícito' }));
    expect(within(wizard()).getByText(/990/)).toBeTruthy();
  });

  it('Docker: the socket equals root, and without SFTP it uses its own SSH login', async () => {
    setup();
    await createServer();
    await choose('Docker');
    expect(within(wizard()).getAllByRole('note')[0]?.textContent).toContain('root');
    expect(within(wizard()).getByRole('radio', { name: 'SSH propio' }).getAttribute('aria-checked')).toBe('true');
  });
});
