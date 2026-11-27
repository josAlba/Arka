/**
 * xterm.js behind a small handle (SDD §14.11): `fit`, `web-links` and `search` addons, the
 * colours of the app tokens (`--term-*`, read from the CSS so both themes follow), 256
 * colours and truecolor. Tests replace the factory (`setXtermFactory`): jsdom has no canvas.
 */
import { FitAddon } from '@xterm/addon-fit';
import { SearchAddon } from '@xterm/addon-search';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { Terminal, type ITheme } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';

export interface XtermOptions {
  fontSize: number;
  /** A link was clicked (⌘-click on macOS, Ctrl-click elsewhere). */
  openLink(uri: string): void;
  /** Keys the terminal must not take (search, zoom): `true` when handled. */
  onShortcut(event: KeyboardEvent): boolean;
}

export interface XtermHandle {
  /** Opens the terminal in `parent` the first time, then moves its element there. */
  mount(parent: HTMLElement): void;
  unmount(): void;
  write(data: Uint8Array | string): void;
  /** Fits the terminal to its parent; the new size, if it is shown. */
  fit(): { cols: number; rows: number } | null;
  readonly size: { cols: number; rows: number };
  focus(): void;
  setFontSize(size: number): void;
  /** Reads the `--term-*` tokens again (theme changed). */
  refreshTheme(): void;
  onData(listener: (data: string) => void): () => void;
  onResize(listener: (size: { cols: number; rows: number }) => void): () => void;
  findNext(query: string): boolean;
  findPrevious(query: string): boolean;
  clearSearch(): void;
  dispose(): void;
}

export type XtermFactory = (options: XtermOptions) => XtermHandle;

const ANSI = [
  'black',
  'red',
  'green',
  'yellow',
  'blue',
  'magenta',
  'cyan',
  'white',
  'brightBlack',
  'brightRed',
  'brightGreen',
  'brightYellow',
  'brightBlue',
  'brightMagenta',
  'brightCyan',
  'brightWhite',
] as const;

/** The theme of xterm.js from the tokens of the current theme. */
export function themeFromTokens(read: (name: string) => string): ITheme {
  const theme: ITheme = {
    background: read('--term-bg'),
    foreground: read('--term-fg'),
    cursor: read('--term-cursor'),
    cursorAccent: read('--term-bg'),
    selectionBackground: read('--term-selection'),
  };
  ANSI.forEach((name, i) => {
    theme[name] = read(`--term-ansi-${i}`);
  });
  return theme;
}

function readToken(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

function monoFont(): string {
  return readToken('--font-mono') || 'ui-monospace, monospace';
}

export const createXterm: XtermFactory = (options) => {
  const term = new Terminal({
    allowProposedApi: true,
    fontFamily: monoFont(),
    fontSize: options.fontSize,
    lineHeight: 1.15,
    cursorBlink: true,
    scrollback: 5000,
    macOptionIsMeta: true,
    theme: themeFromTokens(readToken),
  });
  const fit = new FitAddon();
  const search = new SearchAddon();
  term.loadAddon(fit);
  term.loadAddon(search);
  term.loadAddon(new WebLinksAddon((event, uri) => {
    event.preventDefault();
    options.openLink(uri);
  }));
  term.attachCustomKeyEventHandler((event) => !(event.type === 'keydown' && options.onShortcut(event)));
  const element = document.createElement('div');
  element.className = 'arka-xterm h-full w-full';
  let opened = false;
  const matchColours = () => ({
    matchBackground: readToken('--term-ansi-3').slice(0, 7) || '#fbbf24',
    matchOverviewRuler: readToken('--term-ansi-3').slice(0, 7) || '#fbbf24',
    activeMatchBackground: readToken('--term-ansi-2').slice(0, 7) || '#34d399',
    activeMatchColorOverviewRuler: readToken('--term-ansi-2').slice(0, 7) || '#34d399',
  });

  return {
    mount(parent) {
      parent.appendChild(element);
      if (!opened) {
        term.open(element);
        opened = true;
      }
    },
    unmount() {
      element.remove();
    },
    write: (data) => term.write(data),
    fit() {
      if (!opened || !element.isConnected || element.clientWidth === 0) return null;
      fit.fit();
      return { cols: term.cols, rows: term.rows };
    },
    get size() {
      return { cols: term.cols, rows: term.rows };
    },
    focus: () => term.focus(),
    setFontSize(size) {
      term.options.fontSize = size;
    },
    refreshTheme() {
      term.options.theme = themeFromTokens(readToken);
    },
    onData(listener) {
      const d = term.onData(listener);
      return () => d.dispose();
    },
    onResize(listener) {
      const d = term.onResize(listener);
      return () => d.dispose();
    },
    findNext: (query) => search.findNext(query, { decorations: matchColours() }),
    findPrevious: (query) => search.findPrevious(query, { decorations: matchColours() }),
    clearSearch: () => search.clearDecorations(),
    dispose() {
      element.remove();
      term.dispose();
    },
  };
};
