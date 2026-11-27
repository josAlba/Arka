import { describe, expect, it } from 'vitest';
import { browseToBackend, explorerCellFromBackend, explorerRowsFromBackend, openExplorerToBackend } from './explorer';

describe('explorer mappers', () => {
  it('sends absent options as null and drops empty filters', () => {
    expect(openExplorerToBackend({ versionId: 'v', createIndexes: false })).toEqual({ versionId: 'v', tables: null, sampleRows: null, createIndexes: false });
    expect(openExplorerToBackend({ versionId: 'v', tables: ['a'], sampleRows: 10, createIndexes: true })).toEqual({ versionId: 'v', tables: ['a'], sampleRows: 10, createIndexes: true });
    expect(
      browseToBackend({
        explorerId: 'e',
        table: 't',
        sort: [{ column: 'a', desc: true }],
        filters: [
          { column: 'a', op: 'contains', value: '' },
          { column: 'b', op: 'isNull', value: 'ignored' },
          { column: 'c', op: 'gt', value: '5' },
        ],
        offset: 200,
        limit: 200,
      }).filters,
    ).toEqual([
      { column: 'b', op: 'isNull', value: null },
      { column: 'c', op: 'gt', value: '5' },
    ]);
  });

  it('turns nulls of the bindings into absent fields', () => {
    expect(
      explorerRowsFromBackend({
        columns: [{ name: 'a', sqliteType: null, kind: 'integer' }],
        rows: [{ rowid: '1', cells: [{ kind: 'text', value: 'x', fullLength: null }, { kind: 'blob', size: 3, head: 'ffd8ff', mime: 'image/jpeg' }] }],
        total: 1,
        offset: 0,
      }),
    ).toEqual({
      columns: [{ name: 'a', kind: 'integer' }],
      rows: [{ rowid: '1', cells: [{ kind: 'text', value: 'x' }, { kind: 'blob', size: 3, head: 'ffd8ff', mime: 'image/jpeg' }] }],
      total: 1,
      offset: 0,
    });
    expect(explorerCellFromBackend({ kind: 'null', text: null, base64: null, size: 0, mime: null, truncated: false })).toEqual({ kind: 'null', size: 0, truncated: false });
  });
});
