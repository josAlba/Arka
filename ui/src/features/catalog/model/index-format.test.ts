import { describe, expect, it } from 'vitest';
import type { ReportTableDto } from '@/lib/contracts';
import { kindChar, octal, pageWindow, permString, phaseColor, sortTables, timelineAxis, toggleFolder } from './index-format';

describe('permissions', () => {
  it('reads like ls -l', () => {
    expect(permString(0o644)).toBe('rw-r--r--');
    expect(permString(0o755)).toBe('rwxr-xr-x');
    expect(permString(0o600)).toBe('rw-------');
    expect(permString(0o777)).toBe('rwxrwxrwx');
    expect(permString(0o4755)).toBe('rwsr-xr-x');
    expect(permString(0o1777)).toBe('rwxrwxrwt');
    expect(permString(0o2644)).toBe('rw-r-Sr--');
    expect(permString(undefined)).toBe('—');
  });
  it('octal and kind', () => {
    expect(octal(0o644)).toBe('0644');
    expect(octal(0o100644)).toBe('0644');
    expect(octal(undefined)).toBe('—');
    expect([kindChar('dir'), kindChar('symlink'), kindChar('file')]).toEqual(['d', 'l', '-']);
  });
});

describe('phase colours', () => {
  it('uses the --phase-* tokens and a neutral fallback', () => {
    expect(phaseColor('extracting')).toBe('var(--phase-extracting)');
    expect(phaseColor('dumping')).toBe('var(--fg-3)');
  });
});

describe('table sorting', () => {
  const t = (name: string, rows?: number): ReportTableDto => ({ name, kind: 'table', ...(rows !== undefined ? { rows } : {}) });
  const tables = [t('b', 10), t('a', 300), t('c'), t('d', 10)];
  it('by a number, absent last, ties by name', () => {
    expect(sortTables(tables, 'rows', 'desc').map((x) => x.name)).toEqual(['a', 'b', 'd', 'c']);
    expect(sortTables(tables, 'rows', 'asc').map((x) => x.name)).toEqual(['b', 'd', 'a', 'c']);
  });
  it('by name, without touching the input', () => {
    expect(sortTables(tables, 'name', 'asc').map((x) => x.name)).toEqual(['a', 'b', 'c', 'd']);
    expect(tables.map((x) => x.name)).toEqual(['b', 'a', 'c', 'd']);
  });
});

describe('timeline axis', () => {
  it('puts every path on one axis, oldest left, and marks the first appearance', () => {
    const axis = timelineAxis([
      {
        path: 'a',
        changes: 1,
        points: [
          { versionId: 'v3', createdAt: '2026-11-03T00:00:00Z', size: 1, changed: true },
          { versionId: 'v1', createdAt: '2026-11-01T00:00:00Z', size: 1, changed: true },
        ],
      },
      { path: 'b', changes: 0, points: [{ versionId: 'v2', createdAt: '2026-11-02T00:00:00Z', size: 1, changed: true }] },
    ]);
    expect(axis.rows[0]?.marks.map((m) => [m.versionId, m.x, m.first])).toEqual([
      ['v1', 0, true],
      ['v3', 1, false],
    ]);
    expect(axis.rows[1]?.marks[0]?.x).toBe(0.5);
  });
  it('a single instant sits in the middle; nothing is an empty axis', () => {
    expect(timelineAxis([{ path: 'a', changes: 0, points: [{ versionId: 'v', createdAt: '2026-11-01T00:00:00Z', size: 1, changed: true }] }]).rows[0]?.marks[0]?.x).toBe(0.5);
    expect(timelineAxis([])).toEqual({ from: 0, to: 0, rows: [] });
  });
});

describe('lazy tree', () => {
  it('opens a folder and closing it forgets the folders below', () => {
    let s = toggleFolder(new Set(), 'shop');
    s = toggleFolder(s, 'shop/app');
    s = toggleFolder(s, 'shopping');
    expect([...s].sort()).toEqual(['shop', 'shop/app', 'shopping']);
    expect([...toggleFolder(s, 'shop')]).toEqual(['shopping']);
  });
});

describe('page window', () => {
  it('1-based, clamped to the total', () => {
    expect(pageWindow(0, 50, 312)).toEqual({ from: 1, to: 50 });
    expect(pageWindow(300, 12, 312)).toEqual({ from: 301, to: 312 });
    expect(pageWindow(0, 0, 0)).toEqual({ from: 0, to: 0 });
  });
});
