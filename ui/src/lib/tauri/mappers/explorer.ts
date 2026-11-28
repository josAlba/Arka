/**
 * Mappers of the data explorer (SDD §14.13): the bindings send optional values as `null`;
 * the contracts of `contracts-explorer.ts` use absent fields. Pure.
 */
import type {
  ExplorerExportDto as BExport,
  ExplorerPreviewDto as BPreview,
  ExplorerProgressDto as BProgress,
  ExplorerQueryResultDto as BQueryResult,
  ExplorerRowsDto as BRows,
  ExplorerSessionDto as BSession,
  ExplorerCellValueDto as BCellValue,
} from '@/bindings';
import type {
  BrowseTableRequestDto,
  ExplorerCellValueDto,
  ExplorerExportDto,
  ExplorerPreviewDto,
  ExplorerProgressDto,
  ExplorerQueryResultDto,
  ExplorerRowsDto,
  ExplorerSessionDto,
  OpenExplorerDto,
} from '@/lib/contracts-explorer';
import { dropNulls } from './common';

export const explorerPreviewFromBackend = (dto: BPreview): ExplorerPreviewDto => dropNulls(dto);
export const explorerSessionFromBackend = (dto: BSession): ExplorerSessionDto => dropNulls(dto);
export const explorerProgressFromBackend = (dto: BProgress[]): ExplorerProgressDto[] => dropNulls(dto);
export const explorerRowsFromBackend = (dto: BRows): ExplorerRowsDto => dropNulls(dto);
export const explorerCellFromBackend = (dto: BCellValue): ExplorerCellValueDto => dropNulls(dto);
export const explorerQueryFromBackend = (dto: BQueryResult): ExplorerQueryResultDto => dropNulls(dto);
export const explorerExportFromBackend = (dto: BExport): ExplorerExportDto => dropNulls(dto);

/** `OpenDataExplorer`: absent options are `null` for the backend. */
export function openExplorerToBackend(req: OpenExplorerDto) {
  return {
    versionId: req.versionId,
    tables: req.tables && req.tables.length > 0 ? req.tables : null,
    sampleRows: req.sampleRows ?? null,
    createIndexes: req.createIndexes,
  };
}

/** `BrowseExplorerTable`: filters without a value (except the unary ones) are dropped. */
export function browseToBackend(req: BrowseTableRequestDto) {
  return {
    explorerId: req.explorerId,
    table: req.table,
    sort: req.sort.map((s) => ({ column: s.column, desc: s.desc })),
    filters: req.filters
      .filter((f) => f.op === 'isNull' || f.op === 'isNotNull' || (f.value ?? '') !== '')
      .map((f) => ({ column: f.column, op: f.op, value: f.op === 'isNull' || f.op === 'isNotNull' ? null : (f.value ?? null) })),
    offset: req.offset,
    limit: req.limit,
  };
}
