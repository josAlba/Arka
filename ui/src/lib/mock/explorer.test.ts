/**
 * The mock data explorer with a real SQLite (sql.js loaded from disk): conversion with
 * progress, sheet pages with filters and sort, whole cells, SQL, rejected writes and exports.
 */
import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import initSqlJs from 'sql.js';
import { afterEach, describe, expect, it } from 'vitest';
import type { ExplorerProgressDto } from '../contracts-explorer';
import { cellOf, toCsv, toJson, whereOf, type SqlLoader } from './explorer';
import { createMockBackend, type MockBackend } from './index';

const require = createRequire(import.meta.url);
const loader: SqlLoader = () => initSqlJs({ wasmBinary: readFileSync(require.resolve('sql.js/dist/sql-wasm.wasm')).buffer });

let mock: MockBackend | null = null;
afterEach(() => {
  mock?.stop();
  mock = null;
});

async function readyExplorer(tables = ['customers', 'products']) {
  mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 }, sqlLoader: loader });
  const m = mock;
  const v = (await m.listVersions({ planIds: ['plan-shop'], statuses: ['available'] }, { offset: 0, limit: 1 })).items[0];
  if (!v) throw new Error('no version');
  const progress: ExplorerProgressDto[] = [];
  m.onExplorerProgress((p) => progress.push(...p));
  const id = await m.openDataExplorer({ versionId: v.id, tables, sampleRows: 300, createIndexes: true });
  let now = Date.now();
  for (let i = 0; i < 50 && (await m.getDataExplorer(id)).state !== 'ready'; i++) {
    now += 500;
    m.explorer.tick(now);
    await new Promise((r) => setTimeout(r, 20));
  }
  return { m, id, progress, versionId: v.id };
}

describe('mock explorer', () => {
  it('previews the version from its index and converts the chosen tables with progress', async () => {
    const { m, id, progress, versionId } = await readyExplorer();
    const preview = await m.previewDataExplorer(versionId);
    expect(preview.supported).toBe(true);
    expect(preview.tables.length).toBeGreaterThan(5);
    expect(preview.openExplorerId).toBe(id);
    expect(progress.some((p) => p.state === 'preparing' && p.tablesTotal === 2)).toBe(true);
    expect(progress.at(-1)?.state).toBe('ready');
    const session = await m.getDataExplorer(id);
    expect(session.tables.map((t) => t.name)).toEqual(['customers', 'products']);
    expect(session.tables[0]?.rows).toBe(300);
    const price = session.tables[1]?.columns.find((c) => c.name === 'price');
    expect(price).toMatchObject({ originalType: 'decimal(30,10)', sqliteType: 'TEXT', kind: 'decimal' });
    expect(session.tables[0]?.indexes.every((i) => i.created)).toBe(true);
    expect(session.objects.some((o) => o.kind === 'view')).toBe(true);
  });

  it('pages, filters and sorts in SQLite, and reads whole cells', async () => {
    const { m, id } = await readyExplorer();
    const page = await m.browseExplorerTable({ explorerId: id, table: 'customers', sort: [{ column: 'balance', desc: true }], filters: [{ column: 'city', op: 'equals', value: 'Madrid' }], offset: 0, limit: 50 });
    expect(page.total).toBeGreaterThan(0);
    expect(page.total).toBeLessThan(300);
    const city = page.columns.findIndex((c) => c.name === 'city');
    const balance = page.columns.findIndex((c) => c.name === 'balance');
    const balances = page.rows.map((r) => {
      const cell = r.cells[balance];
      return cell?.kind === 'text' ? Number(cell.value) : NaN;
    });
    expect(page.rows.every((r) => r.cells[city]?.kind === 'text' && r.cells[city].value === 'Madrid')).toBe(true);
    expect([...balances].sort((a, b) => b - a)).toEqual(balances);
    const nulls = await m.browseExplorerTable({ explorerId: id, table: 'customers', sort: [], filters: [{ column: 'phone', op: 'isNull' }], offset: 0, limit: 5 });
    expect(nulls.rows[0]?.cells[page.columns.findIndex((c) => c.name === 'phone')]).toEqual({ kind: 'null' });

    const products = await m.browseExplorerTable({ explorerId: id, table: 'products', sort: [], filters: [], offset: 0, limit: 1 });
    const image = products.columns.findIndex((c) => c.name === 'image');
    expect(products.rows[0]?.cells[image]).toMatchObject({ kind: 'blob', mime: 'image/png' });
    const whole = await m.getExplorerCell({ explorerId: id, table: 'products', rowid: products.rows[0]?.rowid ?? '', column: 'image' });
    expect(whole.mime).toBe('image/png');
    expect(atob(whole.base64 ?? '').slice(1, 4)).toBe('PNG');
  });

  it('runs read-only SQL: writes are refused and the data stays', async () => {
    const { m, id } = await readyExplorer();
    const ok = await m.runExplorerQuery({ explorerId: id, queryId: 'q1', sql: 'SELECT COUNT(*) AS n FROM customers' });
    expect(ok).toMatchObject({ status: 'ok', columns: [{ name: 'n' }], rows: [{ cells: [{ kind: 'integer', value: '300' }] }] });
    for (const sql of ['DELETE FROM customers', "UPDATE customers SET city = 'x'", 'DROP TABLE customers', 'CREATE TABLE t (a)']) {
      const ro = await m.runExplorerQuery({ explorerId: id, queryId: 'q2', sql });
      expect(ro.status, sql).toBe('readOnly');
    }
    const bad = await m.runExplorerQuery({ explorerId: id, queryId: 'q3', sql: 'SELEC 1' });
    expect(bad.status).toBe('error');
    const limited = await m.runExplorerQuery({ explorerId: id, queryId: 'q4', sql: 'SELECT * FROM customers', maxRows: 10 });
    expect(limited.rows).toHaveLength(10);
    expect(limited.truncated).toBe(true);
    expect((await m.runExplorerQuery({ explorerId: id, queryId: 'q5', sql: 'SELECT COUNT(*) FROM customers' })).rows[0]?.cells[0]).toEqual({ kind: 'integer', value: '300' });
  });

  it('exports whole results, and closing forgets the explorer', async () => {
    const { m, id } = await readyExplorer();
    const csv = await m.exportExplorerResult({ explorerId: id, queryId: 'x', sql: 'SELECT id, notes FROM customers ORDER BY id', format: 'csv' });
    expect(csv).toMatchObject({ status: 'ok', fileName: 'shop-consulta.csv', rows: 300 });
    expect(csv.content.split('\r\n')[0]).toBe('id,notes');
    const json = await m.exportExplorerResult({ explorerId: id, queryId: 'x', sql: 'SELECT id FROM customers ORDER BY id LIMIT 2', format: 'json' });
    expect(JSON.parse(json.content)).toEqual([{ id: 1 }, { id: 2 }]);
    await m.closeDataExplorer(id);
    await expect(m.getDataExplorer(id)).rejects.toThrow();
  });
});

describe('mock explorer helpers', () => {
  it('builds the WHERE of the sheet with numbers as numbers', () => {
    const w = whereOf(
      [
        { column: 'total', op: 'gt', value: '10' },
        { column: 'name', op: 'contains', value: '50%_' },
        { column: 'x', op: 'isNull' },
      ],
      (c) => c === 'total',
    );
    expect(w.sql).toBe(` WHERE CAST("total" AS REAL) > ? AND CAST("name" AS TEXT) LIKE ? ESCAPE '\\' AND "x" IS NULL`);
    expect(w.params).toEqual([10, '%50\\%\\_%']);
  });

  it('cuts cells and writes CSV/JSON', () => {
    expect(cellOf('x'.repeat(5), 3)).toEqual({ kind: 'text', value: 'xxx', fullLength: 5 });
    expect(cellOf(2.5)).toEqual({ kind: 'real', value: '2.5' });
    expect(cellOf(new Uint8Array([1, 2]))).toEqual({ kind: 'blob', size: 2, head: '0102' });
    expect(toCsv(['a', 'b'], [['x,"y"', null], [1, new Uint8Array([255])]])).toBe('a,b\r\n"x,""y""",\r\n1,0xff\r\n');
    expect(JSON.parse(toJson(['a'], [[null], ['🚀']]))).toEqual([{ a: null }, { a: '🚀' }]);
  });
});
