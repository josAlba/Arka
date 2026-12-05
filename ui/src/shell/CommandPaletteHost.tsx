/**
 * ⌘K host: keeps the shortcut always available while the palette itself (cmdk and the
 * stores and queries of every feature it offers) is imported only when first opened.
 * Once loaded it stays mounted so its exit animation and focus handling keep working.
 */
import { Suspense, lazy, useEffect, useState } from 'react';
import { useCommandPalette } from './commandPaletteStore';

const CommandPalette = lazy(() => import('./CommandPalette').then((m) => ({ default: m.CommandPalette })));

export function CommandPaletteHost() {
  const open = useCommandPalette((s) => s.open);
  const setOpen = useCommandPalette((s) => s.setOpen);
  const [loaded, setLoaded] = useState(false);
  // Official "adjust state while rendering" pattern: it stays loaded after the first open.
  if (open && !loaded) setLoaded(true);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setOpen(!useCommandPalette.getState().open);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [setOpen]);

  if (!loaded) return null;
  return (
    <Suspense fallback={null}>
      <CommandPalette />
    </Suspense>
  );
}
