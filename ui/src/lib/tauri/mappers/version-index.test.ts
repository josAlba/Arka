import { describe, expect, it } from 'vitest';
import type { SearchFilesDto as BSearchFilesDto, VersionComparisonDto as BVersionComparisonDto, VersionReportDto as BVersionReportDto } from '@/bindings';
import {
  compareToBackend,
  comparisonFromBackend,
  exportedReportFromBackend,
  searchFilesFromBackend,
  searchFilesToBackend,
  versionFilesFromBackend,
  versionReportFromBackend,
} from './version-index';

const SUMMARY: BVersionReportDto['summary'] = {
  versionId: 'v1',
  runId: 'r1',
  planId: 'p1',
  planName: 'shop',
  serverId: 's1',
  serverName: 'web-01',
  kind: 'files',
  status: 'available',
  createdAt: '2026-11-26T03:15:00Z',
  finishedAt: null,
  trigger: 'scheduled',
  file: 'shop/2026-11-26_031500.zip',
  appVersion: null,
  compression: 'zstd-3',
  encryption: null,
  originalBytes: 10,
  storedBytes: 5,
  sha256: 'ab',
  sha256OfContent: null,
  contents: '2 ficheros',
  warnings: 1,
  durationMs: 1_000,
};

describe('version report', () => {
  it('drops nulls and narrows the log levels', () => {
    const out = versionReportFromBackend({
      hasIndex: true,
      formatVersion: 1,
      summary: SUMMARY,
      host: { name: 'Mac', os: 'macOS', osVersion: null, model: null },
      server: null,
      plan: null,
      phases: [{ phase: 'extracting', attempt: 1, startedAt: 'a', finishedAt: null, durationMs: 5, bytes: 1, items: 2, outcome: null }],
      tables: [],
      objects: [],
      warnings: [{ at: 'a', code: 'file_changed', path: null, message: 'x' }],
      log: [
        { at: 'a', level: 'info', message: 'one' },
        { at: 'b', level: 'WARNING', message: 'two' },
        { at: 'c', level: 'error', message: 'three' },
        { at: 'd', level: 'trace', message: 'four' },
      ],
      tree: null,
    });
    expect(out.summary).not.toHaveProperty('finishedAt');
    expect(out.host).toEqual({ name: 'Mac', os: 'macOS' });
    expect(out).not.toHaveProperty('server');
    expect(out).not.toHaveProperty('tree');
    expect(out.phases[0]).toEqual({ phase: 'extracting', attempt: 1, startedAt: 'a', durationMs: 5, bytes: 1, items: 2 });
    expect(out.warnings[0]).toEqual({ at: 'a', code: 'file_changed', message: 'x' });
    expect(out.log.map((l) => l.level)).toEqual(['info', 'warn', 'error', 'info']);
  });
});

describe('version files', () => {
  it('lists folders first, then by name, without nulls', () => {
    const out = versionFilesFromBackend({
      versionId: 'v1',
      hasIndex: true,
      dir: 'shop',
      entries: [
        { name: 'z.php', path: 'shop/z.php', isDir: false, size: 1, files: 1, file: { path: 'shop/z.php', kind: 'file', size: 1, status: 'stored', sha256: null, mode: 420 } },
        { name: 'app', path: 'shop/app', isDir: true, size: 9, files: 3, file: null },
        { name: 'a.php', path: 'shop/a.php', isDir: false, size: 1, files: 1, file: null },
      ],
    });
    expect(out.entries.map((e) => e.name)).toEqual(['app', 'a.php', 'z.php']);
    expect(out.entries[0]).not.toHaveProperty('file');
    expect(out.entries[2]?.file).toEqual({ path: 'shop/z.php', kind: 'file', size: 1, status: 'stored', mode: 420 });
  });
});

describe('search', () => {
  it('sends exactly one of query and glob, trimmed, and nulls for the rest', () => {
    expect(searchFilesToBackend({ query: '  config.php ' })).toEqual({ query: 'config.php', glob: null, planId: null, serverId: null, from: null, to: null, limit: null });
    expect(searchFilesToBackend({ query: 'x', glob: ' **/*.php ', planId: 'p', limit: 50 })).toEqual({
      query: null,
      glob: '**/*.php',
      planId: 'p',
      serverId: null,
      from: null,
      to: null,
      limit: 50,
    });
    expect(searchFilesToBackend({ query: '   ', glob: '' })).toMatchObject({ query: null, glob: null });
  });

  it('groups newest first and timeline points oldest first', () => {
    const res: BSearchFilesDto = {
      groups: [
        { versionId: 'old', planId: 'p', planName: 'n', serverName: 's', createdAt: '2026-11-01T00:00:00Z', matches: [] },
        { versionId: 'new', planId: 'p', planName: 'n', serverName: 's', createdAt: '2026-11-20T00:00:00Z', matches: [{ path: 'a', size: 1, sha256: null, mtime: null, status: 'stored', changed: true }] },
      ],
      timelines: [
        {
          path: 'a',
          changes: 1,
          points: [
            { versionId: 'new', createdAt: '2026-11-20T00:00:00Z', sha256: 'b', size: 1, changed: true },
            { versionId: 'old', createdAt: '2026-11-01T00:00:00Z', sha256: 'a', size: 1, changed: true },
          ],
        },
      ],
      totalMatches: 1,
      truncated: false,
      versionsScanned: 2,
      versionsWithoutIndex: 3,
    };
    const out = searchFilesFromBackend(res);
    expect(out.groups.map((g) => g.versionId)).toEqual(['new', 'old']);
    expect(out.groups[0]?.matches[0]).toEqual({ path: 'a', size: 1, status: 'stored', changed: true });
    expect(out.timelines[0]?.points.map((p) => p.versionId)).toEqual(['old', 'new']);
    expect(out.versionsWithoutIndex).toBe(3);
  });
});

describe('compare', () => {
  it('maps the UI page (offset/limit) to a backend page', () => {
    expect(compareToBackend({ a: 'a', b: 'b', page: { offset: 100, limit: 50 } })).toEqual({ a: 'a', b: 'b', change: null, page: { page: 2, pageSize: 50 } });
    expect(compareToBackend({ a: 'a', b: 'b', change: 'added', page: { offset: 30, limit: 50 } })).toEqual({ a: 'a', b: 'b', change: 'added', page: { page: 0, pageSize: 50 } });
  });

  it('turns the files page into offsets and drops nulls', () => {
    const res: BVersionComparisonDto = {
      a: { versionId: 'a', createdAt: 'x', planName: 'n', hasIndex: true },
      b: { versionId: 'b', createdAt: 'y', planName: 'n', hasIndex: true },
      comparable: true,
      added: 1,
      removed: 0,
      modified: 0,
      unchanged: 4,
      addedBytes: 10,
      removedBytes: 0,
      files: { items: [{ path: 'n.php', change: 'added', sizeA: null, sizeB: 10, sha256A: null, sha256B: 'ff', mtimeA: null, mtimeB: null }], total: 1, page: 2, pageSize: 25 },
      tables: [{ name: 'orders', change: null, rowsA: 1, rowsB: 1, contentChanged: false }],
    };
    const out = comparisonFromBackend(res);
    expect(out.files).toEqual({ items: [{ path: 'n.php', change: 'added', sizeB: 10, sha256B: 'ff' }], total: 1, offset: 50 });
    expect(out.tables).toEqual([{ name: 'orders', rowsA: 1, rowsB: 1, contentChanged: false }]);
  });
});

describe('export', () => {
  it('passes the file name and the page through', () => {
    expect(exportedReportFromBackend({ fileName: 'informe.html', html: '<!DOCTYPE html>' })).toEqual({ fileName: 'informe.html', html: '<!DOCTYPE html>' });
  });
});
