/**
 * Entry of the quick panel (SDD §14.15): `main.tsx` lazy-loads it in the `tray-panel` window
 * (`window.__ARKA_VIEW__ = 'tray'`, or `?view=tray` in a browser) instead of the whole app.
 */
import { createRoot } from 'react-dom/client';
import { TrayApp } from './components/TrayApp';

export function mountTray(container: HTMLElement): void {
  createRoot(container).render(<TrayApp />);
}
