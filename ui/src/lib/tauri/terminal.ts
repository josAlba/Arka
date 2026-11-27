/**
 * The terminal (SDD §14.11) over the generated `commands.*`: the output of a session arrives
 * as `ArrayBuffer`s on a Tauri `Channel` (binary, no JSON events) and its end, once, on a
 * second channel.
 */
import { Channel } from '@tauri-apps/api/core';
import { commands, type TerminalEndDto as BackendEnd } from '@/bindings';
import type { TerminalBackend, TerminalEndDto, TerminalTargetDto } from '@/lib/contracts-terminal';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

function endFromBackend(end: BackendEnd): TerminalEndDto {
  return { reason: end.reason, code: end.code ?? null, message: end.message ?? null };
}

export function createTauriTerminal(): TerminalBackend {
  return {
    listTerminalTargets: async () =>
      (await call(commands.listTerminalTargets())).map(
        (t): TerminalTargetDto => ({ serverId: t.serverId, kind: t.kind ?? null, unavailable: t.unavailable ?? null }),
      ),
    openTerminal: async (req, streams) => {
      const output = new Channel<ArrayBuffer>();
      output.onmessage = (chunk) => streams.output(new Uint8Array(chunk));
      const ended = new Channel<BackendEnd>();
      ended.onmessage = (end) => streams.ended(endFromBackend(end));
      const opened = await call(commands.openTerminal(req.serverId, req.cwd ?? null, req.cols, req.rows, output, ended));
      return { ...opened, cwd: opened.cwd ?? null };
    },
    writeTerminal: async (terminalId, data) => {
      await call(commands.writeTerminal(terminalId, data));
    },
    resizeTerminal: async (terminalId, cols, rows) => {
      await call(commands.resizeTerminal(terminalId, cols, rows));
    },
    closeTerminal: async (terminalId) => {
      await call(commands.closeTerminal(terminalId));
    },
    closeAllTerminals: async () => {
      await call(commands.closeAllTerminals());
    },
    openTerminalLink: async (url) => {
      await call(commands.openTerminalLink(url));
    },
  };
}
