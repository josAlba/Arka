import '@fontsource-variable/inter';
import '@fontsource-variable/jetbrains-mono';
import './index.css';
import './i18n';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { applyInitialAppearance } from './design-system/applyAppearance';

applyInitialAppearance();

const container = document.getElementById('root');
if (!container) throw new Error('#root not found');

/**
 * The quick panel of the menu bar (SDD §14.15) is the same Vite app in its own window: it
 * loads only its feature, never the whole app.
 */
function trayView(): boolean {
  return Reflect.get(window, '__ARKA_VIEW__') === 'tray' || new URLSearchParams(window.location.search).get('view') === 'tray';
}

if (trayView()) {
  void import('./features/tray/entry').then(({ mountTray }) => mountTray(container));
} else {
  void import('./app/App').then(({ App }) =>
    createRoot(container).render(
      <StrictMode>
        <App />
      </StrictMode>,
    ),
  );
}
