/**
 * The sessions of the terminal panel, outside React: one xterm.js per tab (kept while the
 * tab lives, so switching tabs never loses the scrollback), its output, its input (queued:
 * keys arrive at the server in order) and its size. `openTerminal` is the public API of the
 * feature (`entry.ts`).
 */
import i18n from '@/i18n';
import { BackendError } from '@/lib/errors';
import type { TerminalEndDto } from '@/lib/contracts-terminal';
import { getBackend } from '@/lib/ipc';
import { useTerminalUi, type TerminalTab } from './store';
import { createXterm, type XtermFactory, type XtermHandle } from './xterm';

interface Connection {
  xterm: XtermHandle;
  /** Input not sent yet. */
  queue: string;
  flushing: boolean;
  resizeTimer: ReturnType<typeof setTimeout> | null;
  disposers: (() => void)[];
}

const connections = new Map<string, Connection>();
let factory: XtermFactory = createXterm;
let seq = 0;

/** Test seam: jsdom has no canvas. */
export function setXtermFactory(next: XtermFactory | null): void {
  factory = next ?? createXterm;
}

/** Shortcuts of the panel inside the terminal (search, zoom), wired by the panel. */
let shortcutHandler: (event: KeyboardEvent) => boolean = () => false;
export function setShortcutHandler(handler: (event: KeyboardEvent) => boolean): void {
  shortcutHandler = handler;
}

/** Links of the output open in the system browser. */
function linkOpener(uri: string): void {
  if (/^https?:\/\//i.test(uri)) void getBackend().openTerminalLink(uri).catch(() => undefined);
}

const ui = () => useTerminalUi.getState();
const tabOf = (key: string): TerminalTab | undefined => ui().tabs.find((t) => t.key === key);
const DIM = '\u001b[2m';
const RESET = '\u001b[0m';

function connection(key: string): Connection {
  let conn = connections.get(key);
  if (!conn) {
    const xterm = factory({
      fontSize: ui().fontSize,
      openLink: (uri) => linkOpener(uri),
      onShortcut: (event) => shortcutHandler(event),
    });
    const created: Connection = { xterm, queue: '', flushing: false, resizeTimer: null, disposers: [] };
    created.disposers.push(
      xterm.onData((data) => send(key, data)),
      xterm.onResize(({ cols, rows }) => scheduleResize(key, cols, rows)),
    );
    connections.set(key, created);
    conn = created;
  }
  return conn;
}

/** The xterm of a tab (the view mounts it). */
export function xtermOf(key: string): XtermHandle | null {
  return tabOf(key) ? connection(key).xterm : null;
}

/** Why an open failed, for the message of the tab. */
export function classifyOpenError(error: unknown): { error: string; detail: string } {
  const detail = error instanceof BackendError ? (error.details ?? error.code) : error instanceof Error ? error.message : String(error);
  const code = error instanceof BackendError ? error.code : '';
  if (/HostKeyUnknown|hostKeyUnknown/.test(detail)) return { error: 'hostKeyUnknown', detail };
  if (/HostKeyMismatch/.test(detail)) return { error: 'hostKeyMismatch', detail };
  if (/AuthFailed|authentication/i.test(detail)) return { error: 'auth', detail };
  if (code === 'unavailable' && /too many terminals/.test(detail)) return { error: 'tooMany', detail };
  if (/Network|Timeout|not reachable|refused|timed out/i.test(detail)) return { error: 'network', detail };
  return { error: 'generic', detail };
}

async function connect(key: string): Promise<void> {
  const tab = tabOf(key);
  if (!tab) return;
  const conn = connection(key);
  const size = conn.xterm.fit() ?? conn.xterm.size;
  let ended: TerminalEndDto | null = null;
  try {
    const opened = await getBackend().openTerminal(
      { serverId: tab.serverId, cwd: tab.cwd, cols: Math.max(1, size.cols), rows: Math.max(1, size.rows) },
      {
        output: (bytes) => connections.get(key)?.xterm.write(bytes),
        ended: (end) => {
          ended = end;
          onEnded(key, end);
        },
      },
    );
    if (!tabOf(key)) {
      // The tab closed while connecting.
      void getBackend().closeTerminal(opened.terminalId).catch(() => undefined);
      return;
    }
    ui().patchTab(key, {
      terminalId: opened.terminalId,
      serverName: opened.serverName,
      kind: opened.kind,
      ...(ended ? {} : { status: 'open' as const }),
    });
    void flush(key);
  } catch (e) {
    if (!tabOf(key)) return;
    ui().patchTab(key, { status: 'failed', terminalId: null, ...classifyOpenError(e) });
  }
}

function onEnded(key: string, end: TerminalEndDto): void {
  const conn = connections.get(key);
  if (!tabOf(key)) return;
  conn?.xterm.write(`\r\n${DIM}${i18n.t(end.reason === 'lost' ? 'terminal:output.lost' : 'terminal:output.exited')}${RESET}\r\n`);
  if (conn) conn.queue = '';
  ui().patchTab(key, end.reason === 'lost'
    ? { status: 'lost', detail: end.message ?? undefined, terminalId: null }
    : { status: 'exited', exitCode: end.code, terminalId: null });
}

/** Keys typed or pasted (also from the panel, e.g. a command to run). */
export function send(key: string, data: string): void {
  const conn = connections.get(key);
  const tab = tabOf(key);
  if (!conn || !tab || (tab.status !== 'open' && tab.status !== 'connecting')) return;
  conn.queue += data;
  void flush(key);
}

async function flush(key: string): Promise<void> {
  const conn = connections.get(key);
  if (!conn || conn.flushing) return;
  conn.flushing = true;
  try {
    for (;;) {
      const tab = tabOf(key);
      if (!tab?.terminalId || tab.status !== 'open' || !conn.queue) break;
      const chunk = conn.queue;
      conn.queue = '';
      try {
        await getBackend().writeTerminal(tab.terminalId, chunk);
      } catch {
        // The session ended meanwhile: its end arrives on its channel.
        break;
      }
    }
  } finally {
    conn.flushing = false;
  }
}

function scheduleResize(key: string, cols: number, rows: number): void {
  const conn = connections.get(key);
  if (!conn) return;
  if (conn.resizeTimer) clearTimeout(conn.resizeTimer);
  conn.resizeTimer = setTimeout(() => {
    conn.resizeTimer = null;
    const tab = tabOf(key);
    if (tab?.terminalId && tab.status === 'open') void getBackend().resizeTerminal(tab.terminalId, cols, rows).catch(() => undefined);
  }, 80);
}

/** Opens a terminal tab on a server, optionally in a folder. Returns the key of the tab. */
export function openTerminal({ serverId, cwd, serverName }: { serverId: string; cwd?: string | null; serverName?: string }): string {
  const key = `tab-${++seq}`;
  ui().addTab({ key, serverId, serverName: serverName ?? '', cwd: cwd ?? null, kind: null, terminalId: null, status: 'connecting' });
  void connect(key);
  return key;
}

/** "Reconectar": a new session in the same tab (the scrollback stays). */
export function reconnect(key: string): void {
  const tab = tabOf(key);
  if (!tab || tab.status === 'open' || tab.status === 'connecting') return;
  connections.get(key)?.xterm.write(`\r\n${DIM}${i18n.t('terminal:output.reconnecting')}${RESET}\r\n`);
  ui().patchTab(key, { status: 'connecting', terminalId: null, error: undefined, detail: undefined, exitCode: undefined });
  void connect(key);
}

/** Closes a tab and its session. */
export function closeTab(key: string): void {
  const tab = tabOf(key);
  if (!tab) return;
  if (tab.terminalId) void getBackend().closeTerminal(tab.terminalId).catch(() => undefined);
  const conn = connections.get(key);
  if (conn) {
    if (conn.resizeTimer) clearTimeout(conn.resizeTimer);
    for (const d of conn.disposers) d();
    conn.xterm.dispose();
    connections.delete(key);
  }
  ui().removeTab(key);
}

/** Every tab (tests, sign-out of the page). */
export function closeAllTabs(): void {
  for (const tab of [...ui().tabs]) closeTab(tab.key);
}

let orphansClosed = false;
/** Once per page load: sessions of a previous page (a reload) have no tab any more. */
export function closeOrphanSessions(): void {
  if (orphansClosed) return;
  orphansClosed = true;
  void getBackend().closeAllTerminals().catch(() => undefined);
}

/** Applies the font size to every terminal. */
export function applyFontSize(size: number): void {
  for (const conn of connections.values()) {
    conn.xterm.setFontSize(size);
    conn.xterm.fit();
  }
}

/** The theme changed: the terminals read their tokens again. */
export function refreshThemes(): void {
  for (const conn of connections.values()) conn.xterm.refreshTheme();
}
