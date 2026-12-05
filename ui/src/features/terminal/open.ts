/**
 * Lightweight entry point of the terminal: opens the tab and loads the xterm session
 * on demand. Keeping this away from `session.ts` (which imports xterm.js) means the
 * terminal runtime only reaches the initial JS when the user opens a terminal.
 */
import { getBackend } from '@/lib/ipc';
import { addTerminalTab } from './tabs';

let orphansClosed = false;

/** Opens a terminal tab on a server, optionally in a folder. Returns the key of the tab. */
export function openTerminal({ serverId, cwd, serverName }: { serverId: string; cwd?: string | null; serverName?: string }): string {
  const key = addTerminalTab({ serverId, cwd, serverName });
  void import('./session').then((session) => session.connectTab(key));
  return key;
}

/** Closes a tab and its session (the xterm session loads on demand). */
export function closeTerminalTab(key: string): void {
  void import('./session').then((session) => session.closeTab(key));
}

/** Once per page load: sessions of a previous page (a reload) have no tab any more. */
export function closeOrphanSessions(): void {
  if (orphansClosed) return;
  orphansClosed = true;
  void getBackend().closeAllTerminals().catch(() => undefined);
}
