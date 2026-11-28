/**
 * Version index (SDD §12.3): `GetVersionReport`, `ListVersionFiles`, `SearchFiles`,
 * `CompareVersions` and `ExportVersionReport`. Same shapes as the bindings; the mappers drop
 * `null`s, narrow free-form strings (log level) to the contract unions and fix the orders the
 * screens rely on (folders first, groups newest first, timeline points oldest first).
 */
import type {
  CompareVersions,
  ExportedReportDto as BExportedReportDto,
  ReportLogLineDto as BReportLogLineDto,
  SearchFiles,
  SearchFilesDto as BSearchFilesDto,
  VersionComparisonDto as BVersionComparisonDto,
  VersionFilesDto as BVersionFilesDto,
  VersionReportDto as BVersionReportDto,
} from '@/bindings';
import type {
  CompareRequestDto,
  ExportedReportDto,
  ReportLogLineDto,
  SearchFilesDto,
  SearchFilesRequestDto,
  VersionComparisonDto,
  VersionFilesDto,
  VersionReportDto,
} from '@/lib/contracts';
import { pageFromBackend, pageToBackend } from './catalog';
import { dropNulls } from './common';

const LOG_LEVELS: readonly ReportLogLineDto['level'][] = ['info', 'warn', 'error'];

function logLevel(level: string): ReportLogLineDto['level'] {
  return LOG_LEVELS.find((l) => l === level.toLowerCase()) ?? (level.toLowerCase() === 'warning' ? 'warn' : 'info');
}

function logLineFromBackend(l: BReportLogLineDto): ReportLogLineDto {
  return { at: l.at, level: logLevel(l.level), message: l.message };
}

export function versionReportFromBackend(r: BVersionReportDto): VersionReportDto {
  const out = dropNulls(r);
  return { ...out, log: r.log.map(logLineFromBackend) };
}

const folderFirst = (a: { isDir: boolean; name: string }, b: { isDir: boolean; name: string }) =>
  Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name);

export function versionFilesFromBackend(f: BVersionFilesDto): VersionFilesDto {
  const out = dropNulls(f);
  return { ...out, entries: [...out.entries].sort(folderFirst) };
}

/** Exactly one of `query` / `glob` (the glob wins when both are typed). Blank values are absent. */
export function searchFilesToBackend(req: SearchFilesRequestDto): SearchFiles {
  const glob = req.glob?.trim() || null;
  const query = glob ? null : req.query?.trim() || null;
  return {
    query,
    glob,
    planId: req.planId ?? null,
    serverId: req.serverId ?? null,
    from: req.from ?? null,
    to: req.to ?? null,
    limit: req.limit ?? null,
  };
}

const newerFirst = (a: { createdAt: string }, b: { createdAt: string }) => (a.createdAt < b.createdAt ? 1 : a.createdAt > b.createdAt ? -1 : 0);

export function searchFilesFromBackend(s: BSearchFilesDto): SearchFilesDto {
  const out = dropNulls(s);
  return {
    ...out,
    groups: [...out.groups].sort(newerFirst),
    timelines: out.timelines.map((tl) => ({ ...tl, points: [...tl.points].sort((a, b) => -newerFirst(a, b)) })),
  };
}

export function compareToBackend(req: CompareRequestDto): CompareVersions {
  const limit = Math.max(1, req.page.limit);
  const page = pageToBackend(req.page) ?? { page: Math.floor(Math.max(0, req.page.offset) / limit), pageSize: limit };
  return { a: req.a, b: req.b, change: req.change ?? null, page };
}

export function comparisonFromBackend(c: BVersionComparisonDto): VersionComparisonDto {
  const out = dropNulls(c);
  return { ...out, files: pageFromBackend(c.files, (d) => dropNulls(d)) };
}

export function exportedReportFromBackend(e: BExportedReportDto): ExportedReportDto {
  return { fileName: e.fileName, html: e.html };
}
