/**
 * The data explorer against the mock backend (a real SQLite through sql.js): the dialog and
 * the conversion, the virtual sheet, the inspector, the SQL editor (⌘⏎) and the read-only
 * answer, plus the sheet and the inspector on their own.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import initSqlJs from 'sql.js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend, type MockBackend } from '@/lib/mock';
import { CellInspector } from './components/CellInspector';
import { Grid } from './components/Grid';
import { SqlEditor } from './components/SqlEditor';
import { resultColumns } from './model/results';
import { DataExplorerHost } from './DataExplorerHost';
import { exploreBlock, exploreVersion } from './entry';
import { useExplorerUi } from './store';

const require = createRequire(import.meta.url);
const loader = () => initSqlJs({ wasmBinary: readFileSync(require.resolve('sql.js/dist/sql-wasm.wasm')).buffer });

let mock: MockBackend;

beforeEach(() => {
  // jsdom has no layout: the virtual sheet sees a 1200 × 640 viewport.
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(DOMRect.fromRect({ width: 1200, height: 640 }));
  vi.spyOn(Element.prototype, 'clientHeight', 'get').mockReturnValue(640);
  vi.spyOn(Element.prototype, 'clientWidth', 'get').mockReturnValue(1200);
  // CodeMirror measures text ranges.
  Range.prototype.getClientRects ??= () => ({ length: 0, item: () => null, [Symbol.iterator]: [][Symbol.iterator] }) as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect ??= () => DOMRect.fromRect({ width: 0, height: 0 });
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
  mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 }, sqlLoader: loader });
  setBackend(mock);
});

afterEach(() => {
  cleanup();
  act(() => useExplorerUi.setState({ prepare: null, explorerId: null }));
  mock.stop();
  setBackend(null);
  vi.restoreAllMocks();
});

function wrap(node: ReactNode) {
  return (
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>{node}</TooltipProvider>
    </QueryClientProvider>
  );
}

describe('data explorer', () => {
  it('opens a version: dialog, conversion, sheet and inspector', async () => {
    const v = (await mock.listVersions({ planIds: ['plan-shop'], statuses: ['available'] }, { offset: 0, limit: 1 })).items[0];
    if (!v) throw new Error('no version');
    const open = vi.spyOn(mock, 'openDataExplorer');
    render(wrap(<DataExplorerHost />));
    act(() => exploreVersion(v.id));
    const dialog = await screen.findByRole('dialog', { name: /^Explorar datos · shop/ });
    await within(dialog).findByTestId('explore-cards');
    fireEvent.click(within(dialog).getByRole('radio', { name: 'Elegir' }));
    fireEvent.click(within(dialog).getByRole('button', { name: 'Ninguna' }));
    fireEvent.click(within(dialog).getByRole('checkbox', { name: 'orders' }));
    fireEvent.click(within(dialog).getByRole('radio', { name: 'Muestra' }));
    fireEvent.click(within(dialog).getByRole('button', { name: 'Explorar' }));
    await waitFor(() => expect(open).toHaveBeenCalledWith({ versionId: v.id, tables: ['orders'], sampleRows: 10_000, createIndexes: false }));

    const win = await screen.findByTestId('explorer-window');
    expect(within(win).getByTestId('readonly-badge')?.textContent).toContain('Copia temporal · solo lectura · no afecta al servidor');
    // Drive the conversion of the mock.
    let now = Date.now();
    await waitFor(
      async () => {
        now += 600;
        act(() => mock.explorer.tick(now));
        await new Promise((r) => setTimeout(r, 10));
        expect(within(win).getByTestId('explorer-grid')).toBeTruthy();
      },
      { timeout: 8_000 },
    );
    const grid = within(win).getByTestId('explorer-grid');
    await waitFor(() => expect(grid.querySelectorAll('[data-row]').length).toBeGreaterThan(5));
    expect(within(win).getByTestId('sheet-count')?.textContent).toContain('2500 filas');

    // The status of the first row, read whole by the inspector.
    const header = [...grid.querySelectorAll('[role="columnheader"]')].map((h) => h.getAttribute('data-column'));
    const cell = grid.querySelector(`[data-row="0"] > :nth-child(${header.indexOf('status') + 1})`);
    if (!cell) throw new Error('no cell');
    const cellSpy = vi.spyOn(mock, 'getExplorerCell');
    fireEvent.doubleClick(cell);
    const inspector = await within(win).findByTestId('cell-inspector');
    const text = await within(inspector).findByTestId('inspector-text');
    expect(cellSpy).toHaveBeenCalledWith(expect.objectContaining({ table: 'orders', rowid: '1', column: 'status' }));
    expect(['pending', 'paid', 'shipped', 'delivered', 'cancelled', 'refunded']).toContain(text.textContent);
  }, 20_000);

  it('says why a version cannot be explored', () => {
    expect(exploreBlock({ kind: 'files', status: 'available' })).toBe('notDatabase');
    expect(exploreBlock({ kind: 'database', status: 'deleted' })).toBe('unavailable');
    expect(exploreBlock({ kind: 'database', status: 'available' })).toBeNull();
  });
});

describe('sheet', () => {
  it('renders the visible rows, typed cells, sorting and keyboard selection', () => {
    const onSort = vi.fn();
    const onSelect = vi.fn();
    const onOpen = vi.fn();
    const onRange = vi.fn();
    render(
      wrap(
        <Grid
          label="Filas"
          columns={[
            { name: 'id', kind: 'integer', primaryKey: true },
            { name: 'note', kind: 'text' },
            { name: 'photo', kind: 'binary' },
            { name: 'born', kind: 'date' },
          ]}
          rowCount={10_000}
          row={(i) =>
            i < 50
              ? {
                  rowid: String(i + 1),
                  cells: [
                    { kind: 'integer', value: String(i + 1) },
                    i === 0 ? { kind: 'null' } : { kind: 'text', value: `nota ${i}` },
                    { kind: 'blob', size: 4_096, head: '89504e47', mime: 'image/png' },
                    { kind: 'text', value: '0000-00-00' },
                  ],
                }
              : undefined
          }
          onRange={onRange}
          sort={[{ column: 'id', desc: true }]}
          onSort={onSort}
          selected={{ row: 0, col: 0 }}
          onSelect={onSelect}
          onOpen={onOpen}
        />,
      ),
    );
    const grid = screen.getByRole('grid', { name: 'Filas' });
    // Virtual: far fewer DOM rows than rows.
    const rows = grid.querySelectorAll('[data-row]');
    expect(rows.length).toBeGreaterThan(10);
    expect(rows.length).toBeLessThan(80);
    expect(onRange).toHaveBeenCalled();
    expect(within(grid).getAllByText('NULL')[0]).toBeTruthy();
    expect(within(grid).getAllByText(/^Imagen · 4/).length).toBeGreaterThan(0);
    expect(grid.querySelector('[data-column="id"]')?.getAttribute('aria-sort')).toBe('descending');
    fireEvent.click(within(grid).getByRole('button', { name: 'Ordenar por note' }));
    expect(onSort).toHaveBeenCalledWith('note');
    fireEvent.keyDown(grid, { key: 'ArrowDown' });
    expect(onSelect).toHaveBeenCalledWith({ row: 1, col: 0 });
    fireEvent.keyDown(grid, { key: 'Enter' });
    expect(onOpen).toHaveBeenCalledWith({ row: 0, col: 0 });
  });

  it('infers the kind of result columns from their values', () => {
    expect(
      resultColumns({
        status: 'ok',
        columns: [{ name: 'n' }, { name: 's' }, { name: 'b' }, { name: 'k', kind: 'decimal' }],
        rows: [{ cells: [{ kind: 'integer', value: '1' }, { kind: 'null' }, { kind: 'blob', size: 1, head: '00' }, { kind: 'text', value: '1.5' }] }, { cells: [{ kind: 'integer', value: '2' }, { kind: 'text', value: 'x' }, { kind: 'null' }, { kind: 'null' }] }],
        truncated: false,
        maxRows: 10,
        elapsedMs: 1,
      }),
    ).toEqual([
      { name: 'n', kind: 'integer' },
      { name: 's', kind: 'text' },
      { name: 'b', kind: 'binary' },
      { name: 'k', kind: 'decimal' },
    ]);
  });
});

describe('inspector', () => {
  it('shows a BLOB of a result in hexadecimal and long text whole', () => {
    const { rerender } = render(
      wrap(<CellInspector explorerId="e" column={{ name: 'data' }} row={{ cells: [] }} rowNumber={3} cell={{ kind: 'blob', size: 3, head: '00ff41' }} onClose={() => undefined} />),
    );
    expect(screen.getByTestId('inspector-hex')?.textContent).toContain('00 ff 41');
    expect(screen.getByTestId('inspector-hex')?.textContent).toContain('··A');
    rerender(wrap(<CellInspector explorerId="e" column={{ name: 'note' }} row={{ cells: [] }} rowNumber={3} cell={{ kind: 'text', value: 'línea 1\nlínea 2 🚀' }} onClose={() => undefined} />));
    expect(screen.getByTestId('inspector-text')?.textContent).toContain('línea 1\nlínea 2 🚀');
    expect(screen.getByText(/caracteres/)?.textContent).toContain('17 caracteres');
    rerender(wrap(<CellInspector explorerId="e" column={{ name: 'attrs', kind: 'json' }} row={{ cells: [] }} rowNumber={1} cell={{ kind: 'text', value: '{"a":"x \\"y\\"","n":[1,null]}' }} onClose={() => undefined} />));
    expect(screen.getByTestId('inspector-json').textContent).toBe('{\n  "a": "x \\"y\\"",\n  "n": [\n    1,\n    null\n  ]\n}');
  });
});

describe('SQL editor', () => {
  it('shows the SQL and runs it with ⌘⏎', async () => {
    const onRun = vi.fn();
    const onChange = vi.fn();
    render(<SqlEditor value="SELECT * FROM customers" onChange={onChange} onRun={onRun} schema={{ customers: ['id', 'city'] }} label="Editor SQL" placeholder="…" />);
    const content = await screen.findByLabelText('Editor SQL');
    expect(content?.textContent).toContain('SELECT * FROM customers');
    fireEvent.keyDown(content, { key: 'Enter', ctrlKey: true });
    expect(onRun).toHaveBeenCalled();
  });
});
