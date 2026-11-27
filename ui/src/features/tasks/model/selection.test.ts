import { describe, expect, it } from 'vitest';
import { initialDraft } from './draft';
import { dbCheckState, selectedTables, toggleDatabase, toggleTable } from './selection';

const NAMES = ['a', 'b', 'c'];
const base = { ...initialDraft('s1'), database: 'shop' };

describe('hierarchical table selection', () => {
  it('tri-state of the database checkbox', () => {
    expect(dbCheckState(base, 'shop', 3)).toBe(true);
    expect(dbCheckState({ ...base, allTables: false, tables: ['a'] }, 'shop', 3)).toBe('mixed');
    expect(dbCheckState({ ...base, allTables: false, tables: [] }, 'shop', 3)).toBe(false);
    expect(dbCheckState(base, 'other', 3)).toBe(false);
  });
  it('unchecking a table of "all" leaves the rest', () => {
    expect(toggleTable(base, 'shop', 'b', false, NAMES, 3)).toEqual({ type: 'tables', database: 'shop', all: false, tables: ['a', 'c'] });
  });
  it('checking the last missing table becomes "all"', () => {
    expect(toggleTable({ ...base, allTables: false, tables: ['a', 'c'] }, 'shop', 'b', true, NAMES, 3)).toEqual({ type: 'tables', database: 'shop', all: true, tables: [] });
  });
  it('a table of another database switches the selection to it', () => {
    expect(toggleTable(base, 'crm', 'x', true, ['x', 'y'], 2)).toEqual({ type: 'tables', database: 'crm', all: false, tables: ['x'] });
  });
  it('database checkbox selects or clears every table', () => {
    expect(toggleDatabase('crm', true)).toEqual({ type: 'tables', database: 'crm', all: true, tables: [] });
    expect(toggleDatabase('shop', false)).toEqual({ type: 'tables', database: 'shop', all: false, tables: [] });
    expect(selectedTables(base, 'shop', NAMES)).toEqual(new Set(NAMES));
  });
});
