/**
 * «Explorador de ficheros…» and «Terminal…» of the «Servidores ▾» menu (SDD §14.2): which
 * servers can open each tool, and the picker that asks for one. Pure, plus a tiny zustand store.
 */
import { create } from 'zustand';
import type { AccessKind } from '@/lib/contracts';
import type { TerminalTargetDto } from '@/lib/contracts-terminal';
import { explorerAccess } from '@/features/files/entry';
import { availabilityOf, reasonKey } from '@/features/terminal/model/availability';

export type ServerTool = 'files' | 'terminal';

export interface ToolServer {
  id: string;
  accesses: readonly AccessKind[];
}

export type Reason = { ns: 'files'; key: 'entry.noAccess' } | { ns: 'terminal'; key: NonNullable<ReturnType<typeof reasonKey>> };

export interface ToolCandidate<S extends ToolServer> {
  server: S;
  /** `null`: it can open the tool; otherwise the i18n key (and its namespace) of the reason. */
  reason: Reason | null;
}

/** Every server, each with whether it can open `tool` (in the order given). */
export function toolCandidates<S extends ToolServer>(
  tool: ServerTool,
  servers: readonly S[],
  terminalTargets: readonly TerminalTargetDto[] | undefined,
): ToolCandidate<S>[] {
  return servers.map((server) => {
    if (tool === 'files') return { server, reason: explorerAccess(server.accesses) ? null : { ns: 'files', key: 'entry.noAccess' } };
    const key = reasonKey(availabilityOf(terminalTargets, server.id));
    return { server, reason: key ? { ns: 'terminal', key } : null };
  });
}

/**
 * The server to open straight away: the only one that can (and nothing still loading). `null`
 * means "ask" — none, several, or the terminal targets not known yet.
 */
export function soleCandidate<S extends ToolServer>(candidates: readonly ToolCandidate<S>[]): S | null {
  if (candidates.some((c) => c.reason?.key === 'unavailable.loading')) return null;
  const able = candidates.filter((c) => c.reason === null);
  return able.length === 1 && able[0] ? able[0].server : null;
}

interface PickerState {
  tool: ServerTool | null;
  open: (tool: ServerTool) => void;
  close: () => void;
}

export const useServerPicker = create<PickerState>()((set) => ({
  tool: null,
  open: (tool) => set({ tool }),
  close: () => set({ tool: null }),
}));
