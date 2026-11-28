/**
 * The xterm.js of the tab in front: mounted into this host, fitted to it on every resize (the
 * size goes to the PTY) and focused. The terminal itself outlives the view (`session.ts`).
 */
import { useEffect, useRef } from 'react';
import { xtermOf } from '../session';
import { useTerminalUi } from '../store';

export function TerminalView({ tabKey, label }: { tabKey: string; label: string }) {
  const host = useRef<HTMLDivElement>(null);
  const fontSize = useTerminalUi((s) => s.fontSize);
  const mode = useTerminalUi((s) => s.mode);

  useEffect(() => {
    const el = host.current;
    const xterm = xtermOf(tabKey);
    if (!el || !xterm) return;
    xterm.mount(el);
    let frame = 0;
    const fit = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        xterm.fit();
      });
    };
    fit();
    xterm.focus();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(fit);
    ro?.observe(el);
    return () => {
      ro?.disconnect();
      if (frame) cancelAnimationFrame(frame);
      xterm.unmount();
    };
  }, [tabKey]);

  // A new font size or panel mode changes how many cells fit.
  useEffect(() => {
    const xterm = xtermOf(tabKey);
    if (!xterm) return;
    xterm.setFontSize(fontSize);
    const frame = requestAnimationFrame(() => xterm.fit());
    return () => cancelAnimationFrame(frame);
  }, [tabKey, fontSize, mode]);

  return <div ref={host} role="group" aria-label={label} className="terminal-host h-full w-full overflow-hidden" data-testid="terminal-host" />;
}
