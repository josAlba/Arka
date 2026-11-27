/** The sessions of the terminal panel against the mock backend (a fake echo shell). */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, type MockBackend } from '@/lib/mock';
import { classifyOpenError, closeAllTabs, closeTab, openTerminal, reconnect, send, setXtermFactory } from './session';
import { useTerminalUi } from './store';
import { eventually, fakeXtermFactory, type FakeXterm } from './test/fakeXterm';
import { BackendError } from '@/lib/errors';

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
  closeAllTabs();
  setXtermFactory(null);
  setBackend(null);
  mock.stop();
});

const tab = (key: string) => useTerminalUi.getState().tabs.find((t) => t.key === key);

describe('terminal sessions', () => {
  it('opens a tab, echoes, runs commands in order and closes the session', async () => {
    const key = openTerminal({ serverId: 'srv-web-01', serverName: 'web-01' });
    expect(tab(key)?.status).toBe('connecting');
    expect(useTerminalUi.getState().active).toBe(key);
    // Keys typed while connecting are queued, not lost.
    created[0]?.type('ech');
    await eventually(() => expect(tab(key)?.status).toBe('open'));
    expect(tab(key)?.kind).toBe('ssh');
    expect(tab(key)?.terminalId).toMatch(/^term-/);
    await eventually(() => expect(created[0]?.text).toContain('deploy@web-01'));
    created[0]?.type('o hola\r');
    send(key, 'pwd\r');
    await eventually(() => expect(created[0]?.text).toContain('/home/deploy'));
    expect(created[0]?.text).toMatch(/echo hola\r\nhola/);
    expect(mock.terminal.openCount).toBe(1);

    closeTab(key);
    expect(tab(key)).toBeUndefined();
    expect(created[0]?.disposed).toBe(true);
    await eventually(() => expect(mock.terminal.openCount).toBe(0));
  });

  it('opens in a folder and forwards resizes to the session', async () => {
    const resize = vi.spyOn(mock, 'resizeTerminal');
    const key = openTerminal({ serverId: 'srv-web-01', cwd: '/var/www/shop' });
    await eventually(() => expect(tab(key)?.status).toBe('open'));
    expect(tab(key)?.serverName).toBe('web-01');
    send(key, 'git status\r');
    await eventually(() => expect(created[0]?.text).toContain('On branch'));
    created[0]?.emitResize(120, 40);
    created[0]?.emitResize(132, 44);
    // Debounced: only the last size goes up.
    await eventually(() => expect(resize).toHaveBeenCalledWith(tab(key)?.terminalId, 132, 44));
    expect(resize).toHaveBeenCalledTimes(1);
  });

  it('an exit ends the tab; a lost connection offers to reconnect in the same tab', async () => {
    const key = openTerminal({ serverId: 'srv-web-01' });
    await eventually(() => expect(tab(key)?.status).toBe('open'));
    send(key, 'exit 2\r');
    await eventually(() => expect(tab(key)?.status).toBe('exited'));
    expect(tab(key)?.exitCode).toBe(2);
    expect(created[0]?.text).toContain('sesión terminada');

    reconnect(key);
    await eventually(() => expect(tab(key)?.status).toBe('open'));
    send(key, 'disconnect\r');
    await eventually(() => expect(tab(key)?.status).toBe('lost'));
    expect(tab(key)?.detail).toContain('was lost');
    // Input to an ended session is dropped.
    send(key, 'ls\r');
    reconnect(key);
    await eventually(() => expect(tab(key)?.status).toBe('open'));
    // One xterm per tab: the scrollback stays across reconnections.
    expect(created).toHaveLength(1);
    expect(created[0]?.text).toContain('reconectando');
  });

  it('a server without a shell fails with its reason', async () => {
    const id = await mock.registerServer({ name: 'ftp-only', host: 'ftp.lan', accesses: [{ kind: 'ftp', port: 21, user: 'u', security: 'explicitTls', password: 'x' }] });
    const targets = await mock.listTerminalTargets();
    expect(targets.find((t) => t.serverId === id)).toEqual({ serverId: id, kind: null, unavailable: 'ftpOnly' });
    expect(targets.find((t) => t.serverId === 'srv-api-02')?.unavailable).toBe('databaseOnly');
    const key = openTerminal({ serverId: id });
    await eventually(() => expect(tab(key)?.status).toBe('failed'));
    // The offline server: a network error.
    const offline = openTerminal({ serverId: 'srv-crm-db' });
    await eventually(() => expect(tab(offline)?.status).toBe('failed'));
  });

  it('closing a tab while it connects closes the session once it opens', async () => {
    const key = openTerminal({ serverId: 'srv-web-01' });
    closeTab(key);
    await new Promise((r) => setTimeout(r, 400));
    expect(mock.terminal.openCount).toBe(0);
  });

  it('classifies the errors of an open', () => {
    expect(classifyOpenError(new BackendError('connector', 'errors.connector', 'connector error HostKeyUnknown: x')).error).toBe('hostKeyUnknown');
    expect(classifyOpenError(new BackendError('connector', 'errors.connector', 'connector error HostKeyMismatch: x')).error).toBe('hostKeyMismatch');
    expect(classifyOpenError(new BackendError('connector', 'errors.connector', 'connector error AuthFailed: no')).error).toBe('auth');
    expect(classifyOpenError(new BackendError('connector', 'errors.connector', 'connector error Network: down')).error).toBe('network');
    expect(classifyOpenError(new BackendError('unavailable', 'errors.unavailable', 'unavailable: too many terminals open')).error).toBe('tooMany');
    expect(classifyOpenError(new Error('boom'))).toEqual({ error: 'generic', detail: 'boom' });
  });
});
