/**
 * The new access forms: PostgreSQL through an SSH tunnel (what reaches `TestAccess`) and
 * FTP without TLS (its warning).
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, MOCK_CAPABILITIES } from '@/lib/mock';
import { ServerEditor } from './ServerEditor';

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

function setup() {
  const mock = createMockBackend({ empty: true, autoStart: false });
  const testAccess = vi.fn(async () => ({ ok: true, latencyMs: 3 }));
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
  fireEvent.change(name, { target: { value: 'db-interna' } });
  fireEvent.change(host, { target: { value: 'db.internal' } });
  return { testAccess };
}

const field = (scope: HTMLElement, label: string) => within(scope).getByLabelText(label, { exact: true });

describe('access forms', () => {
  it('PostgreSQL through a bastion: the steps and what reaches the test', async () => {
    const { testAccess } = setup();
    fireEvent.click(screen.getByRole('button', { name: /^PostgreSQL/ }));
    const section = screen.getByRole('region', { name: 'PostgreSQL' });
    expect(within(section).getByDisplayValue('5432')).toBeTruthy();
    // Without a tunnel: how to reach it, the database, save and test (no SSH step).
    const steps = () => within(section).getAllByRole('listitem').map((li) => li.getAttribute('data-step'));
    expect(steps()).toEqual(['reach', 'database', 'test']);
    fireEvent.change(field(section, 'Usuario'), { target: { value: 'backup' } });
    fireEvent.change(field(section, 'Contraseña'), { target: { value: 'pw' } });
    fireEvent.click(within(section).getByRole('radio', { name: 'Otro servidor (bastión)' }));
    expect(steps()).toEqual(['reach', 'ssh', 'database', 'test']);
    fireEvent.change(field(section, 'Bastión SSH'), { target: { value: 'bastion.example.com' } });
    fireEvent.change(field(section, 'Usuario SSH'), { target: { value: 'jump' } });
    expect(within(section).getByText('Huella SSH sin confirmar todavía: pulsa «Probar SSH».')).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(section).getByRole('button', { name: 'Probar acceso' }));
    });
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(testAccess).toHaveBeenCalledWith({
      host: 'db.internal',
      access: {
        kind: 'postgres',
        port: 5432,
        user: 'backup',
        tls: 'preferred',
        password: 'pw',
        tunnel: { via: 'bastion', host: 'bastion.example.com', credentials: 'own', port: 22, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
      },
    });
  });

  it('through this same server, the tunnel borrows the SFTP login and "Probar SSH" tests only it', async () => {
    const { testAccess } = setup();
    fireEvent.click(screen.getByRole('button', { name: /^SFTP/ }));
    const sftp = screen.getByRole('region', { name: 'SFTP' });
    fireEvent.change(field(sftp, 'Usuario'), { target: { value: 'deploy' } });
    fireEvent.click(screen.getByRole('button', { name: /^MySQL/ }));
    const section = screen.getByRole('region', { name: 'MySQL' });
    fireEvent.click(within(section).getByRole('radio', { name: 'Este mismo servidor' }));
    const borrow = within(section).getByRole('switch', { name: 'Usar las credenciales SFTP' });
    expect(borrow.getAttribute('aria-checked')).toBe('true');
    // Its own SSH fields are hidden: the SFTP access has them.
    expect(within(section).queryByLabelText('Usuario SSH')).toBeNull();
    expect(within(section).getByText('Usa la huella del acceso SFTP.')).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(section).getByRole('button', { name: 'Probar SSH' }));
    });
    await waitFor(() => expect(testAccess).toHaveBeenCalledTimes(1));
    expect(testAccess).toHaveBeenCalledWith(
      expect.objectContaining({
        host: 'db.internal',
        tunnelOnly: true,
        sftp: { port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
        access: expect.objectContaining({ kind: 'mysql', tunnel: { via: 'server', credentials: 'sftp' } }),
      }),
    );
    // Its own login instead: the SSH fields come back, prefilled.
    fireEvent.click(borrow);
    expect((field(section, 'Puerto SSH') as HTMLInputElement).value).toBe('22');
  });

  it('FTP without TLS warns that everything travels in clear', () => {
    setup();
    fireEvent.click(screen.getByRole('button', { name: /^FTP/ }));
    const section = screen.getByRole('region', { name: 'FTP' });
    expect(within(section).queryByRole('note')).toBeNull();
    fireEvent.click(within(section).getByRole('radio', { name: 'FTP sin cifrar' }));
    expect(within(section).getByRole('note').textContent).toContain('Sin cifrar');
    fireEvent.click(within(section).getByRole('radio', { name: 'FTPS implícito' }));
    expect(within(section).getByDisplayValue('990')).toBeTruthy();
  });
});
