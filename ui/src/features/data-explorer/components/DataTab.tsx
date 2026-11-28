/**
 * Tab "Datos" (SDD §14.13): a bar of combinable filters, the virtual sheet of the table (rows
 * fetched by blocks, sorted and filtered in the temporary database) and the inspector of the
 * selected cell.
 */
import { useCallback, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { ExplorerFilterDto, ExplorerSessionDto, ExplorerSortDto, ExplorerTableDto } from '@/lib/contracts-explorer';
import { formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useRowBlocks } from '@/lib/ipc-explorer';
import { activeFilters, nextSort, opsFor } from '../model/filters';
import { FilterBar } from './FilterBar';
import { Grid, type CellPosition, type GridColumn } from './Grid';
import { CellInspector } from './CellInspector';

export function DataTab({ session, table }: { session: ExplorerSessionDto; table: ExplorerTableDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [sort, setSort] = useState<ExplorerSortDto[]>([]);
  const [filters, setFilters] = useState<ExplorerFilterDto[]>([]);
  const [focus, setFocus] = useState<number | null>(null);
  const applied = useMemo(() => activeFilters(filters), [filters]);
  const blocks = useRowBlocks(session.id, table.name, sort, applied);
  const [selected, setSelected] = useState<CellPosition | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const columns = useMemo<GridColumn[]>(
    () => table.columns.map((c) => ({ name: c.name, kind: c.kind, sqliteType: c.sqliteType, primaryKey: c.primaryKey })),
    [table.columns],
  );
  const total = blocks.total ?? 0;
  const onRange = useCallback((start: number, end: number) => blocks.ensure(start, end), [blocks]);

  const addFilter = (column: string) => {
    const kind = table.columns.find((c) => c.name === column)?.kind;
    setFilters((f) => [...f, { column, op: opsFor(kind)[0] ?? 'contains', value: '' }]);
    setFocus(filters.length);
  };
  const selectedRow = selected ? blocks.row(selected.row) : undefined;
  const selectedColumn = selected ? table.columns[selected.col] : undefined;

  return (
    <div className="flex h-full flex-col">
      <FilterBar table={table} filters={filters} onChange={setFilters} onAdd={addFilter} focus={focus} onFocused={() => setFocus(null)} />
      <div className="flex min-h-0 flex-1">
        <div className="min-w-0 flex-1">
          {blocks.loading ? (
            <p className="p-6 text-sm text-fg-3" aria-busy>
              {t('explorer.sheet.loading')}
            </p>
          ) : total === 0 ? (
            <p className="grid h-full place-items-center text-sm text-fg-3" data-testid="sheet-empty">
              {applied.length ? t('explorer.sheet.emptyFiltered') : t('explorer.sheet.empty')}
            </p>
          ) : (
            <Grid
              label={t('explorer.sheet.label', { table: table.name })}
              columns={columns}
              rowCount={total}
              row={blocks.row}
              onRange={onRange}
              sort={sort}
              onSort={(c) => setSort((s) => nextSort(s, c))}
              onFilter={addFilter}
              selected={selected}
              onSelect={setSelected}
              onOpen={(p) => {
                setSelected(p);
                setInspecting(true);
              }}
            />
          )}
        </div>
        {inspecting && selected && selectedColumn && (
          <CellInspector
            explorerId={session.id}
            table={table.name}
            column={selectedColumn}
            row={selectedRow}
            rowNumber={selected.row + 1}
            cell={selectedRow?.cells[selected.col]}
            onClose={() => setInspecting(false)}
          />
        )}
      </div>
      <footer className="flex h-8 shrink-0 items-center gap-3 border-t border-border-1 px-4 text-xs text-fg-3" aria-live="polite" data-testid="sheet-count">
        <span className="num">
          {applied.length > 0 && blocks.total !== undefined
            ? t('explorer.sheet.filtered', { shown: formatNumber(total, locale), total: formatNumber(table.rows, locale) })
            : t('explorer.sheet.rows', { count: blocks.total ?? table.rows, formatted: formatNumber(blocks.total ?? table.rows, locale) })}
        </span>
        {table.sampled && <span className="rounded-full bg-tint-info px-2 text-[11px] text-info">{t('explorer.window.sampledHint')}</span>}
        {!inspecting && selected && (
          <button type="button" className="ml-auto text-info hover:underline" onClick={() => setInspecting(true)}>
            {t('explorer.inspector.title')} ⏎
          </button>
        )}
      </footer>
    </div>
  );
}
