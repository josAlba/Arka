/**
 * The size estimate of the dialog before opening (same rule as the backend:
 * `estimate_table`): each table weighs its estimate in SQLite, scaled by the sample.
 */
import type { ExplorerPreviewDto, ExplorerPreviewTableDto } from '@/lib/contracts-explorer';

export interface ExploreChoice {
  /** `null`: every table. */
  tables: string[] | null;
  /** `null`: whole tables. */
  sampleRows: number | null;
}

export function tableEstimate(t: ExplorerPreviewTableDto, sampleRows: number | null): number {
  if (sampleRows === null || t.rows === undefined || t.rows <= sampleRows || t.rows === 0) return t.estimatedBytes;
  return Math.round((t.estimatedBytes * sampleRows) / t.rows);
}

/** Estimated bytes of the temporary database for a choice. */
export function estimateBytes(preview: ExplorerPreviewDto, choice: ExploreChoice): number {
  if (preview.tables.length === 0) return preview.estimatedBytes;
  return preview.tables
    .filter((t) => choice.tables === null || choice.tables.includes(t.name))
    .reduce((sum, t) => sum + tableEstimate(t, choice.sampleRows), 0);
}

/** Rows that will be converted. */
export function estimateRows(preview: ExplorerPreviewDto, choice: ExploreChoice): number | undefined {
  const tables = preview.tables.filter((t) => choice.tables === null || choice.tables.includes(t.name));
  if (tables.some((t) => t.rows === undefined)) return undefined;
  return tables.reduce((sum, t) => sum + Math.min(t.rows ?? 0, choice.sampleRows ?? Number.POSITIVE_INFINITY), 0);
}

/** The free space does not reach the estimate. */
export function lacksSpace(preview: ExplorerPreviewDto, choice: ExploreChoice): boolean {
  return preview.freeBytes !== undefined && estimateBytes(preview, choice) > preview.freeBytes;
}
