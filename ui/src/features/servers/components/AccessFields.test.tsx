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
  it('PostgreSQL through an SSH tunnel sends the bastion to the test', async () => {
    const { testAccess } = setup();
    fireEvent.click(screen.getByRole('button', { name: /^PostgreSQL/ }));
    const section = screen.getByRole('region', { name: 'PostgreSQL' });
    expect(within(section).getByDisplayValue('5432')).toBeTruthy();
    fireEvent.change(field(section, 'Usuario'), { target: { value: 'backup' } });
    fireEvent.change(field(section, 'Contraseña'), { target: { value: 'pw' } });
    fireEvent.click(within(section).getByRole('switch', { name: 'Conectar a través de un túnel SSH' }));
    const tunnel = within(section).getByRole('group', { name: 'Túnel SSH' });
    fireEvent.change(field(tunnel, 'Bastión SSH'), { target: { value: 'bastion.example.com' } });
    fireEvent.change(field(tunnel, 'Usuario SSH'), { target: { value: 'jump' } });
    expect(within(tunnel).getByText('Huella del bastión sin confirmar todavía.')).toBeTruthy();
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
        tunnel: { host: 'bastion.example.com', port: 22, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519' },
      },
    });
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
