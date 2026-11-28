import { describe, expect, it } from 'vitest';
import type { ExplorerPreviewDto } from '@/lib/contracts-explorer';
import { alignsRight, cellText, columnWidth, fromBase64, fromHex, hexDump, isZeroDate, prettyJson } from './cells';
import { estimateBytes, estimateRows, lacksSpace, tableEstimate } from './estimate';
import { activeFilters, isNumericKind, needsValue, nextSort, opsFor } from './filters';
import { addTab, closeTab, initialTabs, patchTab, remember, HISTORY_MAX } from './sqlTabs';

const preview = (freeBytes?: number): ExplorerPreviewDto => ({
  version: { versionId: 'v', planId: 'p', planName: 'shop', serverId: 's', serverName: 'web', engine: 'mysql', createdAt: '2026-11-27T00:00:00Z', dumpBytes: 3000 },
  supported: true,
  hasIndex: true,
  tables: [
    { name: 'a', rows: 1_000, dumpBytes: 1_000, estimatedBytes: 1_200 },
    { name: 'b', rows: 10, dumpBytes: 500, estimatedBytes: 600 },
  ],
  views: 0,
  routines: 0,
  triggers: 0,
  estimatedBytes: 1_800,
  ...(freeBytes !== undefined ? { freeBytes } : {}),
});

describe('estimate', () => {
  it('scales each table by the sample and sums the chosen ones', () => {
    expect(tableEstimate({ name: 'a', rows: 1_000, estimatedBytes: 1_200 }, 100)).toBe(120);
    expect(tableEstimate({ name: 'b', rows: 10, estimatedBytes: 600 }, 100)).toBe(600);
    expect(estimateBytes(preview(), { tables: null, sampleRows: null })).toBe(1_800);
    expect(estimateBytes(preview(), { tables: null, sampleRows: 100 })).toBe(720);
    expect(estimateBytes(preview(), { tables: ['b'], sampleRows: null })).toBe(600);
    expect(estimateRows(preview(), { tables: null, sampleRows: 100 })).toBe(110);
  });

  it('a version without index estimates the whole dump', () => {
    expect(estimateBytes({ ...preview(), tables: [] }, { tables: null, sampleRows: 5 })).toBe(1_800);
  });

  it('warns when the free space does not reach', () => {
    expect(lacksSpace(preview(1_000), { tables: null, sampleRows: null })).toBe(true);
    expect(lacksSpace(preview(1_000), { tables: null, sampleRows: 100 })).toBe(false);
    expect(lacksSpace(preview(), { tables: null, sampleRows: null })).toBe(false);
  });
});

describe('filters', () => {
  it('offers the conditions that fit the column', () => {
    expect(opsFor('decimal')).toContain('gt');
    expect(opsFor('text')).toContain('contains');
    expect(opsFor('text')).not.toContain('gt');
    expect(opsFor('binary')).toEqual(['isNull', 'isNotNull']);
    expect(isNumericKind('decimal')).toBe(true);
    expect(needsValue('isNull')).toBe(false);
  });

  it('only filters with a value (or unary) apply', () => {
    expect(
      activeFilters([
        { column: 'a', op: 'contains', value: ' ' },
        { column: 'b', op: 'isNull' },
        { column: 'c', op: 'equals', value: 'x' },
      ]).map((f) => f.column),
    ).toEqual(['b', 'c']);
  });

  it('sorting cycles ascending → descending → none', () => {
    const one = nextSort([], 'a');
    expect(one).toEqual([{ column: 'a', desc: false }]);
    const two = nextSort(one, 'a');
    expect(two).toEqual([{ column: 'a', desc: true }]);
    expect(nextSort(two, 'a')).toEqual([]);
    expect(nextSort(two, 'b')).toEqual([{ column: 'b', desc: false }]);
  });
});

describe('cells', () => {
  it('shows values on one line and recognises zero dates', () => {
    expect(cellText({ kind: 'text', value: 'a\nb' })).toBe('a ⏎ b');
    expect(cellText({ kind: 'null' })).toBe('NULL');
    expect(cellText({ kind: 'blob', size: 2, head: '00ff' })).toBe('0x00ff');
    expect(isZeroDate('0000-00-00 00:00:00')).toBe(true);
    expect(isZeroDate('2026-01-01')).toBe(false);
    expect(alignsRight('decimal')).toBe(true);
    expect(alignsRight(undefined, { kind: 'integer', value: '1' })).toBe(true);
    expect(alignsRight('text')).toBe(false);
    expect(columnWidth('integer', 'id')).toBeLessThan(columnWidth('json', 'data'));
  });

  it('formats JSON and dumps bytes', () => {
    expect(prettyJson('{"a":[1,"\\"x\\""]}')).toBe('{\n  "a": [\n    1,\n    "\\"x\\""\n  ]\n}');
    expect(prettyJson('hola')).toBeNull();
    expect(prettyJson('{broken')).toBeNull();
    expect([...fromHex('00ff7f')]).toEqual([0, 255, 127]);
    expect([...fromBase64('AP9/')]).toEqual([0, 255, 127]);
    const dump = hexDump(new Uint8Array([0x89, 0x50, 0x4e, 0x47, ...Array.from({ length: 20 }, (_, i) => 65 + i)]));
    expect(dump).toHaveLength(2);
    expect(dump[0]).toMatchObject({ offset: '00000000', hex: expect.stringMatching(/^89 50 4e 47 41/) as unknown as string });
    expect(dump[0]?.ascii.startsWith('·PNG')).toBe(true);
  });
});

describe('sql tabs', () => {
  it('adds, edits and closes tabs, and keeps a history without duplicates', () => {
    let s = initialTabs('SELECT 1');
    s = addTab(s, 'SELECT 2');
    expect(s.tabs.map((t) => t.n)).toEqual([1, 2]);
    expect(s.active).toBe(s.tabs[1]?.id);
    s = patchTab(s, s.active, { sql: 'SELECT 3' });
    expect(s.tabs[1]?.sql).toBe('SELECT 3');
    s = closeTab(s, s.active);
    expect(s.tabs).toHaveLength(1);
    expect(s.active).toBe(s.tabs[0]?.id);
    // The last tab is emptied, never removed.
    s = closeTab(s, s.active);
    expect(s.tabs).toHaveLength(1);
    expect(s.tabs[0]?.sql).toBe('');
    let h = remember([], 'SELECT 1');
    h = remember(h, '  SELECT 2 ');
    h = remember(h, 'SELECT 1');
    expect(h).toEqual(['SELECT 1', 'SELECT 2']);
    for (let i = 0; i < 40; i++) h = remember(h, `SELECT ${i}`);
    expect(h).toHaveLength(HISTORY_MAX);
  });
});
