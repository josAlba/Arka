/**
 * Public API of the terminal (SDD §14.11), for other features (Git "Abrir terminal aquí",
 * the server panel, ⌘K):
 *
 * - `openTerminal({ serverId, cwd?, serverName? })` opens a tab (and the panel) with a shell on
 *   the server, in `cwd` if given (an absolute path). Returns the key of the tab.
 * - `<OpenTerminalButton serverId=… cwd=… />` is the button, disabled with its reason when the
 *   server cannot open a terminal ("FTP no permite abrir una terminal").
 * - `useTerminalAvailability(serverId)` says whether it can.
 *
 * The xterm session and the panel are imported on demand by their own modules.
 */
export { openTerminal, closeTerminalTab } from './open';
export { OpenTerminalButton } from './components/OpenTerminalButton';
export { useTerminalAvailability, useTerminalTargets } from './hooks/useTerminalTargets';
