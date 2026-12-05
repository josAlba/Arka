/**
 * Tab bookkeeping shared by the two terminal entry points: `open.ts` (the UI, xterm
 * loaded on demand) and `session.ts` (the synchronous session used by tests).
 */
import { useTerminalUi } from './store';

let seq = 0;

/** Adds a connecting tab and returns its key; the caller connects its session. */
export function addTerminalTab({ serverId, cwd, serverName }: { serverId: string; cwd?: string | null; serverName?: string }): string {
  const key = `tab-${++seq}`;
  useTerminalUi.getState().addTab({ key, serverId, serverName: serverName ?? '', cwd: cwd ?? null, kind: null, terminalId: null, status: 'connecting' });
  return key;
}
