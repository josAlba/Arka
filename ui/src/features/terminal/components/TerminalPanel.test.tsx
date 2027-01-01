/** The terminal panel, its tabs and the "Abrir terminal" button (mock backend, fake xterm). */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, type MockBackend } from '@/lib/mock';
import { closeAllTabs, openTerminal, send, setXtermFactory } from '../session';
import { useTerminalUi } from '../store';
import { eventually, fakeXtermFactory, type FakeXterm } from '../test/fakeXterm';
import { OpenTerminalButton } from './OpenTerminalButton';
import { panelShortcut } from '../model/shortcuts';
import { TerminalPanel } from './TerminalPanel';

let mock: MockBackend;
let created: FakeXterm[];

beforeEach(() => {
  mock = createMockBackend({ autoStart: false });
  setBackend(mock);
  const fake = fakeXtermFactory();
  created = fake.created;
  setXtermFactory(fake.factory);
});

afterEach(() => {
  act(() => closeAllTabs());
  cleanup();
  setXtermFactory(null);
  setBackend(null);
  mock.stop();
  useTerminalUi.setState({ mode: 'open', searchOpen: false });
});

function wrap(node: React.ReactNode) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>{node}</TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('open terminal button', () => {
  it('opens a tab on a server with SSH', async () => {
    wrap(<OpenTerminalButton serverId="srv-web-01" serverName="web-01" />);
    const button = await screen.findByRole('button', { name: 'Abrir terminal' });
    fireEvent.click(button);
    expect(useTerminalUi.getState().tabs.map((t) => t.serverId)).toEqual(['srv-web-01']);
  });

  it('is disabled with the reason when the server only has FTP or databases', async () => {
    const id = await mock.registerServer({ name: 'ftp-only', host: 'ftp.lan', accesses: [{ kind: 'ftp', port: 21, user: 'u', security: 'plain', password: 'x' }] });
    wrap(
      <>
        <OpenTerminalButton serverId={id} serverName="ftp-only" variant="icon" />
        <OpenTerminalButton serverId="srv-api-02" serverName="api-02" />
      </>,
    );
    await waitFor(() => expect(screen.getAllByTestId('open-terminal-disabled')[0]?.getAttribute('aria-label')).toContain('FTP no permite abrir una terminal'));
    const [ftp, db] = screen.getAllByTestId('open-terminal-disabled');
    expect(db?.getAttribute('aria-label')).toContain('solo tiene accesos a bases de datos');
    expect(within(ftp as HTMLElement).getByRole('button', { hidden: true })).toHaveProperty('disabled', true);
  });
});

/** Holds every new session in "connecting" until the returned function is called. */
function holdConnections(): () => void {
  const open = mock.openTerminal.bind(mock);
  let release: () => void = () => undefined;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  vi.spyOn(mock, 'openTerminal').mockImplementation(async (req, streams) => {
    await gate;
    return open(req, streams);
  });
  return release;
}

describe('terminal panel', () => {
  it('is hidden without tabs and shows one tab per session with its status', async () => {
    const connect = holdConnections();
    const { container } = wrap(<TerminalPanel />);
    expect(container.querySelector('[role="region"]')).toBeNull();
    act(() => {
      openTerminal({ serverId: 'srv-web-01', serverName: 'web-01' });
      openTerminal({ serverId: 'srv-nas-media', serverName: 'nas-media', cwd: '/volume1/media' });
    });
    const region = await screen.findByRole('region', { name: 'Terminal' });
    const tabs = within(region).getAllByRole('tab');
    expect(tabs).toHaveLength(2);
    expect(tabs[1]?.getAttribute('aria-selected')).toBe('true');
    expect(tabs[1]?.getAttribute('aria-label')).toContain('media');
    expect(within(region).getByRole('status').textContent).toContain('Conectando con nas-media');
    act(() => connect());
    await waitFor(() => expect(within(region).queryByRole('status')).toBeNull());
    expect(created[1]?.mounted).toBe(true);
    fireEvent.click(tabs[0] as HTMLElement);
    await waitFor(() => expect(created[0]?.mounted).toBe(true));
    expect(created[1]?.mounted).toBe(false);
  });

  it('collapses, goes full screen, zooms and offers to reconnect a lost session', async () => {
    wrap(<TerminalPanel />);
    let key = '';
    act(() => {
      key = openTerminal({ serverId: 'srv-web-01', serverName: 'web-01' });
    });
    const region = await screen.findByRole('region', { name: 'Terminal' });
    await eventually(() => expect(useTerminalUi.getState().tabs[0]?.status).toBe('open'));

    fireEvent.click(within(region).getByRole('button', { name: 'Plegar la terminal' }));
    expect(region.getAttribute('data-mode')).toBe('collapsed');
    expect(within(region).queryByTestId('terminal-host')).toBeNull();
    fireEvent.click(within(region).getByRole('button', { name: 'Desplegar la terminal' }));
    fireEvent.click(within(region).getByRole('button', { name: 'Pantalla completa' }));
    expect(region.getAttribute('data-mode')).toBe('full');
    fireEvent.click(within(region).getByRole('button', { name: 'Salir de pantalla completa' }));

    const before = useTerminalUi.getState().fontSize;
    fireEvent.click(within(region).getByRole('button', { name: 'Letra más grande' }));
    await waitFor(() => expect(created[0]?.fontSize).toBe(before + 1));

    act(() => send(key, 'disconnect\r'));
    const status = await within(region).findByRole('status');
    expect(status.textContent).toContain('Se perdió la conexión con web-01');
    fireEvent.click(within(status).getByRole('button', { name: 'Reconectar' }));
    await eventually(() => expect(useTerminalUi.getState().tabs[0]?.status).toBe('open'));

    fireEvent.click(within(region).getByRole('button', { name: 'Cerrar web-01' }));
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Terminal' })).toBeNull());
  });

  it('searches the scrollback', async () => {
    wrap(<TerminalPanel />);
    act(() => {
      openTerminal({ serverId: 'srv-web-01', serverName: 'web-01' });
    });
    const region = await screen.findByRole('region', { name: 'Terminal' });
    await eventually(() => expect(created[0]?.text).toContain('help'));
    fireEvent.click(within(region).getByRole('button', { name: 'Buscar en la terminal' }));
    const input = within(region).getByRole('textbox', { name: 'Buscar en la terminal' });
    fireEvent.change(input, { target: { value: 'help' } });
    expect(created[0]?.searches).toContain('help');
    fireEvent.change(input, { target: { value: 'no-such-text' } });
    expect(within(region).getByText('Sin resultados')).toBeTruthy();
    fireEvent.keyDown(input, { key: 'Escape' });
    expect(within(region).queryByRole('search')).toBeNull();
  });
});

describe('panel shortcuts', () => {
  const key = (init: KeyboardEventInit) => new KeyboardEvent('keydown', init);
  it('⌘F, ⌘+ / ⌘− / ⌘0 on macOS', () => {
    expect(panelShortcut(key({ key: 'f', metaKey: true }), true)).toBe('search');
    expect(panelShortcut(key({ key: '=', metaKey: true }), true)).toBe('bigger');
    expect(panelShortcut(key({ key: '-', metaKey: true }), true)).toBe('smaller');
    expect(panelShortcut(key({ key: '0', metaKey: true }), true)).toBe('reset');
    // Ctrl keys go to the shell on macOS (Ctrl+F moves the cursor).
    expect(panelShortcut(key({ key: 'f', ctrlKey: true }), true)).toBeNull();
    expect(panelShortcut(key({ key: 'a' }), true)).toBeNull();
  });

  it('⌃⇧F and the clipboard keys on Windows and Linux', () => {
    expect(panelShortcut(key({ key: 'F', ctrlKey: true, shiftKey: true }), false)).toBe('search');
    expect(panelShortcut(key({ key: 'f', ctrlKey: true }), false)).toBeNull();
    expect(panelShortcut(key({ key: 'C', ctrlKey: true, shiftKey: true }), false)).toBe('clipboard');
    expect(panelShortcut(key({ key: 'V', ctrlKey: true, shiftKey: true }), false)).toBe('clipboard');
    expect(panelShortcut(key({ key: 'c', ctrlKey: true }), false)).toBeNull();
  });
});
