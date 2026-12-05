/**
 * Mounts the terminal panel only once a tab exists: xterm.js (the heaviest dependency of
 * the terminal) never reaches the initial JS. The panel stays mounted after the first
 * open so its animations and shortcuts keep working.
 */
import { Suspense, lazy, useEffect, useState } from 'react';
import { closeOrphanSessions } from './open';
import { useTerminalUi } from './store';

const TerminalPanel = lazy(() => import('./components/TerminalPanel').then((m) => ({ default: m.TerminalPanel })));

export function TerminalPanelHost() {
  const hasTabs = useTerminalUi((s) => s.tabs.length > 0);
  const [loaded, setLoaded] = useState(false);
  // Official "adjust state while rendering" pattern: it stays loaded after the first open.
  if (hasTabs && !loaded) setLoaded(true);

  // A reload leaves sessions of the previous page behind: close them once, before
  // any new tab exists (the panel now mounts later, so it cannot do this itself).
  useEffect(() => closeOrphanSessions(), []);

  if (!loaded) return null;
  return (
    <Suspense fallback={null}>
      <TerminalPanel />
    </Suspense>
  );
}
