/**
 * Incremental (deduplicated) copies in the UI (ADR-013, SDD §6.3.3 and §14.4): when the wizard
 * recommends the mode, the rough estimate it shows, the badge of an incremental version and the
 * physical against logical space of a repository. Pure: no domain state is computed here (the
 * figures come from the backend); these only shape what is shown.
 */
import type { BackupOptionsDto, ResourceKind } from '@/lib/contracts';
import { compressionRatio } from '@/features/tasks/model/estimate';

export type VersionFormat = 'zip' | 'dedup';

/** The source size from which the incremental mode is recommended (SDD §6.3.3: 5 GB). */
export const RECOMMEND_BYTES = 5e9;
/** … or the number of files (10 000). */
export const RECOMMEND_FILES = 10_000;
/** Days between full reads of every file, by default (ADR-013). */
export const DEFAULT_FULL_READ_DAYS = 30;
/** The daily change the estimate assumes (1 %). */
export const ASSUMED_DAILY_CHANGE = 0.01;
/** Versions the estimate counts ("Con 30 versiones"). */
export const ESTIMATE_VERSIONS = 30;

/** The mode can be chosen: only files sources (a database always goes in a zip). */
export function supportsIncremental(kind: ResourceKind): boolean {
  return kind === 'files';
}

/**
 * The incremental mode is *recommended* (a label, never selected by itself) for a large files
 * source: over 5 GB or 10 000 files, from the preview of the selection.
 */
export function recommendIncremental(kind: ResourceKind, preview: { bytes?: number; files?: number }): boolean {
  if (!supportsIncremental(kind)) return false;
  return (preview.bytes ?? 0) > RECOMMEND_BYTES || (preview.files ?? 0) > RECOMMEND_FILES;
}

/**
 * "Con 30 versiones: ~210 GB en zip, ~9 GB incremental": every zip stores the whole source; an
 * incremental chain stores it once and then what changes (1 % a day, compressed with zstd).
 */
export function estimateModes(
  sourceBytes: number,
  options: Pick<BackupOptionsDto, 'compressionLevel' | 'method'>,
  versions = ESTIMATE_VERSIONS,
): { zipBytes: number; incrementalBytes: number } {
  const zipOne = sourceBytes * compressionRatio('files', options);
  const dedupOne = sourceBytes * compressionRatio('files', { compressionLevel: 3, method: 'zstd' });
  const n = Math.max(1, versions);
  return {
    zipBytes: Math.round(zipOne * n),
    incrementalBytes: Math.round(dedupOne + (n - 1) * dedupOne * ASSUMED_DAILY_CHANGE),
  };
}

/** What a version of the mode adds to its destination, for the retention preview. */
export function versionBytesFor(format: VersionFormat | undefined, sourceBytes: number, options: Pick<BackupOptionsDto, 'compressionLevel' | 'method'>): number {
  if (format !== 'dedup') return Math.round(sourceBytes * compressionRatio('files', options));
  return Math.round(sourceBytes * compressionRatio('files', { compressionLevel: 3, method: 'zstd' }) * ASSUMED_DAILY_CHANGE);
}

/** An incremental version (the backend says so; the file name is not looked at). */
export function isIncremental(v: { format?: VersionFormat }): boolean {
  return v.format === 'dedup';
}

/** Share of the version that was reused (0..1): "98 % sin cambios". */
export function reusedShare(stats: { logicalBytes: number; reusedBytes: number }): number {
  if (!(stats.logicalBytes > 0)) return 0;
  return Math.min(1, Math.max(0, stats.reusedBytes / stats.logicalBytes));
}

/**
 * How many times the logical space fits in the physical one ("ahorro ×13"): `undefined` when
 * there is nothing to compare (an empty repository).
 */
export function savingsFactor(physicalBytes: number, logicalBytes: number): number | undefined {
  if (!(physicalBytes > 0) || !(logicalBytes > 0)) return undefined;
  return logicalBytes / physicalBytes;
}

/** "×13", "×2,4", "×1": one decimal under 10, none above. */
export function formatFactor(factor: number, locale: string): string {
  const digits = factor < 10 ? 1 : 0;
  const n = new Intl.NumberFormat(locale, {
    maximumFractionDigits: digits,
    minimumFractionDigits: 0,
  }).format(factor);
  return `×${n}`;
}

/** The garbage worth showing ("3,2 GB pendientes de compactar"): over 1 MB. */
export function showsGarbage(garbageBytes: number): boolean {
  return garbageBytes >= 1e6;
}

/**
 * The options to save for a source kind: a database never sends the incremental mode, and the
 * full read only goes with it (the backend rejects it with a zip).
 */
export function optionsForKind(options: BackupOptionsDto, kind: ResourceKind): BackupOptionsDto {
  const rest = { ...options };
  if (!supportsIncremental(kind)) {
    if (rest.format === 'dedup') rest.format = 'zip';
  }
  if (rest.format !== 'dedup') delete rest.fullReadEveryDays;
  return rest;
}
