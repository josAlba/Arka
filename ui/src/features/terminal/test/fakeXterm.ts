/** A fake xterm.js for jsdom (no canvas): it remembers what was written and lets tests type. */
import type { XtermFactory, XtermHandle } from '../xterm';

export interface FakeXterm extends XtermHandle {
  readonly text: string;
  type(data: string): void;
  emitResize(cols: number, rows: number): void;
  fontSize: number;
  disposed: boolean;
  mounted: boolean;
  searches: string[];
}

export function fakeXtermFactory(): { factory: XtermFactory; created: FakeXterm[] } {
  const created: FakeXterm[] = [];
  const factory: XtermFactory = (options) => {
    let text = '';
    const data = new Set<(d: string) => void>();
    const resize = new Set<(s: { cols: number; rows: number }) => void>();
    const decoder = new TextDecoder();
    const fake: FakeXterm = {
      fontSize: options.fontSize,
      disposed: false,
      mounted: false,
      searches: [],
      get text() {
        return text;
      },
      size: { cols: 100, rows: 30 },
      mount() {
        fake.mounted = true;
      },
      unmount() {
        fake.mounted = false;
      },
      write(d) {
        text += typeof d === 'string' ? d : decoder.decode(d, { stream: true });
      },
      fit: () => ({ cols: 100, rows: 30 }),
      focus: () => undefined,
      setFontSize(size) {
        fake.fontSize = size;
      },
      refreshTheme: () => undefined,
      onData(l) {
        data.add(l);
        return () => data.delete(l);
      },
      onResize(l) {
        resize.add(l);
        return () => resize.delete(l);
      },
      findNext(q) {
        fake.searches.push(q);
        return text.includes(q);
      },
      findPrevious(q) {
        fake.searches.push(q);
        return text.includes(q);
      },
      clearSearch: () => undefined,
      dispose() {
        fake.disposed = true;
      },
      type(d) {
        for (const l of data) l(d);
      },
      emitResize(cols, rows) {
        for (const l of resize) l({ cols, rows });
      },
    };
    created.push(fake);
    return fake;
  };
  return { factory, created };
}

/** Waits until `check` passes (the mock answers after timers). */
export async function eventually(check: () => void, timeoutMs = 2000): Promise<void> {
  const start = Date.now();
  for (;;) {
    try {
      check();
      return;
    } catch (e) {
      if (Date.now() - start > timeoutMs) throw e;
      await new Promise((r) => setTimeout(r, 10));
    }
  }
}
