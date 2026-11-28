/** Filters of the data sheet: which conditions fit each kind of column. */
import type { ColumnKind, ExplorerFilterDto, ExplorerFilterOp } from '@/lib/contracts-explorer';

const TEXT_OPS: ExplorerFilterOp[] = ['contains', 'notContains', 'equals', 'notEquals', 'startsWith', 'endsWith', 'isNull', 'isNotNull'];
const NUMBER_OPS: ExplorerFilterOp[] = ['equals', 'notEquals', 'gt', 'gte', 'lt', 'lte', 'isNull', 'isNotNull'];
const DATE_OPS: ExplorerFilterOp[] = ['equals', 'gt', 'gte', 'lt', 'lte', 'startsWith', 'contains', 'isNull', 'isNotNull'];
const BINARY_OPS: ExplorerFilterOp[] = ['isNull', 'isNotNull'];

export function isNumericKind(kind: ColumnKind | undefined): boolean {
  return kind === 'integer' || kind === 'real' || kind === 'decimal' || kind === 'bit' || kind === 'boolean';
}

/** The conditions offered for a column, the first one is the default. */
export function opsFor(kind: ColumnKind | undefined): ExplorerFilterOp[] {
  if (isNumericKind(kind)) return NUMBER_OPS;
  if (kind === 'date' || kind === 'dateTime' || kind === 'time') return DATE_OPS;
  if (kind === 'binary') return BINARY_OPS;
  return TEXT_OPS;
}

export function needsValue(op: ExplorerFilterOp): boolean {
  return op !== 'isNull' && op !== 'isNotNull';
}

/** The filters that actually filter (a value, or a unary condition). */
export function activeFilters(filters: ExplorerFilterDto[]): ExplorerFilterDto[] {
  return filters.filter((f) => !needsValue(f.op) || (f.value ?? '').trim() !== '');
}

/** Toggles the sort of a column: none → ascending → descending → none (a single key). */
export function nextSort(sort: { column: string; desc: boolean }[], column: string): { column: string; desc: boolean }[] {
  const current = sort.find((s) => s.column === column);
  if (!current) return [{ column, desc: false }];
  if (!current.desc) return [{ column, desc: true }];
  return [];
}
