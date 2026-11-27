/**
 * Contract of the terminal (SDD §14.11, §15): what the screens use. The output of a session
 * streams as bytes (a binary channel in Tauri), its end arrives once.
 */

/** `'ssh'`: a shell on the server; `'local'`: the shell of this computer ("Este Mac"). */
export type TerminalKind = 'ssh' | 'local';

/** Why a server cannot open a terminal (the button is disabled with the reason). */
export type TerminalUnavailable = 'hostKeyUnknown' | 'ftpOnly' | 'databaseOnly' | 'noShell';

/** `ListTerminalTargets`: one per server. */
export interface TerminalTargetDto {
  serverId: string;
  /** `null` when the server cannot open a terminal. */
  kind: TerminalKind | null;
  unavailable: TerminalUnavailable | null;
}

/** `OpenTerminal`. */
export interface OpenTerminalRequestDto {
  serverId: string;
  /** Absolute folder to open the shell in (a repository…). */
  cwd?: string | null;
  cols: number;
  rows: number;
}

export interface TerminalOpenedDto {
  terminalId: string;
  serverId: string;
  serverName: string;
  kind: TerminalKind;
  cwd: string | null;
  openedAt: string;
}

/** The end of a session. `lost`: the connection dropped ("Reconectar"). */
export interface TerminalEndDto {
  reason: 'exited' | 'lost';
  code: number | null;
  message: string | null;
}

/** Where a session delivers what it prints. */
export interface TerminalStreams {
  output(bytes: Uint8Array): void;
  ended(end: TerminalEndDto): void;
}

export interface TerminalBackend {
  /** `ListTerminalTargets`. */
  listTerminalTargets(): Promise<TerminalTargetDto[]>;
  /** `OpenTerminal`: the output starts flowing into `streams` right away. */
  openTerminal(req: OpenTerminalRequestDto, streams: TerminalStreams): Promise<TerminalOpenedDto>;
  /** Keys and pasted text. */
  writeTerminal(terminalId: string, data: string): Promise<void>;
  resizeTerminal(terminalId: string, cols: number, rows: number): Promise<void>;
  /** `CloseTerminal` (the tab closed). Idempotent. */
  closeTerminal(terminalId: string): Promise<void>;
  /** Closes every session (the page loaded: no tab shows them any more). */
  closeAllTerminals(): Promise<void>;
  /** A link of the output, in the system browser (`http(s)` only). */
  openTerminalLink(url: string): Promise<void>;
}
