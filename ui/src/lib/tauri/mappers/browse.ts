/** Explorer of the wizard: `BrowseSource` and `PreviewFileSelection`. */
import type { BrowseDto, BrowseSource, FileSelectionPreviewDto as BFileSelectionPreviewDto, PreviewFileSelection } from '@/bindings';
import type { BrowseRequestDto, BrowseResultDto, FileSelectionPreviewDto, FileSelectionRequestDto } from '@/lib/contracts';
import { some } from './common';

const DATABASE_ACCESSES = new Set(['mysql', 'postgres']);

/** `path` is the database (→ its tables) of a database access, or the directory of a files access. */
export function browseRequestToBackend(req: BrowseRequestDto): BrowseSource {
  // The tables of a SQLite file of a files access (ADR-007).
  if (req.sqliteFile !== undefined) return { serverId: req.serverId, access: req.access, database: null, path: null, sqliteFile: req.sqliteFile };
  return DATABASE_ACCESSES.has(req.access)
    ? { serverId: req.serverId, access: req.access, database: req.path ?? null, path: null }
    : { serverId: req.serverId, access: req.access, database: null, path: req.path ?? '/' };
}

/** Sizes and counts the server does not report stay absent; a symlink is not navigable. */
export function browseResultFromBackend(b: BrowseDto): BrowseResultDto {
  switch (b.kind) {
    case 'databases':
      return {
        kind: 'databases',
        ...some('engineVersion', b.engineVersion),
        databases: b.items.map((d) => ({ name: d.name, ...some('sizeBytes', d.sizeBytes), ...some('tableCount', d.tableCount) })),
      };
    case 'tables':
      return {
        kind: 'tables',
        database: b.database,
        tables: b.items.map((t) => ({ name: t.name, sizeBytes: t.sizeBytes, ...some('rows', t.rows) })),
      };
    case 'directory':
      return {
        kind: 'directory',
        path: b.path,
        entries: b.items.map((e) => ({
          name: e.name,
          path: e.path,
          isDir: e.kind === 'directory',
          sizeBytes: e.sizeBytes,
          ...some('modifiedAt', e.modifiedAt),
        })),
      };
  }
}

export function fileSelectionRequestToBackend(req: FileSelectionRequestDto): PreviewFileSelection {
  return {
    serverId: req.serverId,
    access: req.access,
    root: req.root,
    include: [...req.include],
    exclude: [...req.exclude],
    followSymlinks: false,
    respectArkaignore: req.respectArkaignore ?? true,
    respectGitignore: req.respectGitignore ?? false,
  };
}

export function fileSelectionFromBackend(p: BFileSelectionPreviewDto): FileSelectionPreviewDto {
  return {
    files: p.files,
    bytes: p.bytes,
    totalFiles: p.totalFiles,
    totalBytes: p.totalBytes,
    sample: [...p.sample],
    truncated: p.truncated,
    ignoreFiles: p.ignoreFiles.map((f) => ({ path: f.path, dir: f.dir, rules: f.rules })),
    ignoredFiles: p.ignoredFiles,
    ignoredBytes: p.ignoredBytes,
    ignoredDirs: p.ignoredDirs,
    ignored: p.ignored.map((e) => ({ path: e.path, isDir: e.isDir, sizeBytes: e.size, file: e.file, line: e.line, pattern: e.pattern })),
    ignoreWarnings: p.ignoreWarnings.map((w) => ({ file: w.file, ...some('line', w.line), message: w.message })),
  };
}
