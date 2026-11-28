/**
 * Tauri implementation of `Backend` (see `./backend`). The UI uses it
 * automatically inside the Tauri webview (`isTauri()`).
 */
export { createTauriBackend, TAURI_CAPABILITIES } from './backend';

/** Inside the Tauri webview (it injects `__TAURI_INTERNALS__` before the page runs). */
export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}
