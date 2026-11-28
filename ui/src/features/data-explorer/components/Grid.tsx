/**
 * The data sheet (SDD §14.13): a virtualized grid (TanStack Table for the columns and their
 * sizes, TanStack Virtual for the rows) that stays fluid with millions of rows because only
 * the visible rows exist and only their blocks are fetched. Typed columns (icon, alignment,
 * NULL, JSON, BLOB and zero dates), sorting from the header, resizable columns, keyboard
 * navigation and a selected cell for the inspector.
 */
import { columnResizingFeature, columnSizingFeature, createColumnHelper, tableFeatures, useTable } from '@tanstack/react-table';
import { useVirtualizer } from '@tanstack/react-virtual';
import {
  ArrowDown,
  ArrowUp,
  Binary,
  Braces,
  Calendar,
  CaseSensitive,
  Clock,
  Filter,
  Hash,
  Image as ImageIcon,
  KeyRound,
  List,
  ToggleLeft,
} from 'lucide-react';
import { useEffect, useMemo, useRef, type KeyboardEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { ColumnKind, ExplorerCellDto, ExplorerRowDto, ExplorerSortDto } from '@/lib/contracts-explorer';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { alignsRight, cellText, columnWidth, isZeroDate } from '../model/cells';

export interface GridColumn {
  name: string;
  kind?: ColumnKind;
  sqliteType?: string;
  primaryKey?: boolean;
}

export interface CellPosition {
  row: number;
  col: number;
}

export interface GridProps {
  label: string;
  columns: GridColumn[];
  rowCount: number;
  row(index: number): ExplorerRowDto | undefined;
  /** The visible rows changed (fetch their blocks). */
  onRange?(start: number, end: number): void;
  sort?: ExplorerSortDto[];
  onSort?(column: string): void;
  onFilter?(column: string): void;
  selected: CellPosition | null;
  onSelect(position: CellPosition): void;
  /** Enter / double click: open the inspector. */
  onOpen?(position: CellPosition): void;
  /** Row numbers start at 1 + this. */
  className?: string;
}

const ROW_HEIGHT = 32;
const NUMBER_WIDTH = 64;
const features = tableFeatures({ columnSizingFeature, columnResizingFeature });
const helper = createColumnHelper<typeof features, ExplorerRowDto>();
const NO_ROWS: ExplorerRowDto[] = [];

const KIND_ICON: Partial<Record<ColumnKind, typeof Hash>> = {
  integer: Hash,
  real: Hash,
  decimal: Hash,
  bit: Binary,
  boolean: ToggleLeft,
  text: CaseSensitive,
  uuid: CaseSensitive,
  date: Calendar,
  dateTime: Calendar,
  time: Clock,
  json: Braces,
  array: Braces,
  enum: List,
  binary: Binary,
};

export function KindIcon({ kind, size = 12, className }: { kind: ColumnKind | undefined; size?: number; className?: string }) {
  const Icon = (kind && KIND_ICON[kind]) ?? CaseSensitive;
  return <Icon size={size} aria-hidden className={className} />;
}

export function Grid({ label, columns, rowCount, row, onRange, sort = [], onSort, onFilter, selected, onSelect, onOpen, className }: GridProps) {
  const { t } = useTranslation();
  const scroll = useRef<HTMLDivElement>(null);
  const defs = useMemo(
    () =>
      helper.columns(
        columns.map((c) =>
          helper.display({
            id: c.name,
            header: c.name,
            size: columnWidth(c.kind, c.name),
            minSize: 64,
            maxSize: 800,
          }),
        ),
      ),
    [columns],
  );
  const table = useTable({ features, columns: defs, data: NO_ROWS, columnResizeMode: 'onChange' });
  const headers = table.getHeaderGroups()[0]?.headers ?? [];
  const widths = headers.map((h) => h.getSize());
  const total = NUMBER_WIDTH + widths.reduce((a, b) => a + b, 0);

  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scroll.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 12,
    initialRect: { width: 1200, height: 640 },
  });
  const items = virtualizer.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;
  useEffect(() => {
    if (rowCount > 0) onRange?.(first, last);
  }, [first, last, rowCount, onRange]);

  const move = (e: KeyboardEvent) => {
    if (!selected) return;
    const delta: Record<string, [number, number]> = { ArrowDown: [1, 0], ArrowUp: [-1, 0], ArrowRight: [0, 1], ArrowLeft: [0, -1], PageDown: [12, 0], PageUp: [-12, 0] };
    const d = delta[e.key];
    if (d) {
      e.preventDefault();
      const next = { row: Math.max(0, Math.min(rowCount - 1, selected.row + d[0])), col: Math.max(0, Math.min(columns.length - 1, selected.col + d[1])) };
      onSelect(next);
      virtualizer.scrollToIndex(next.row, { align: 'auto' });
    } else if (e.key === 'Enter') {
      e.preventDefault();
      onOpen?.(selected);
    }
  };

  return (
    <div
      ref={scroll}
      role="grid"
      aria-label={label}
      aria-rowcount={rowCount + 1}
      aria-colcount={columns.length + 1}
      tabIndex={0}
      onKeyDown={move}
      className={cx('relative h-full overflow-auto overscroll-contain outline-none focus-visible:ring-2 focus-visible:ring-info/30 focus-visible:ring-inset', className)}
      data-testid="explorer-grid"
    >
      <div style={{ width: total, minWidth: '100%' }}>
        <div role="row" aria-rowindex={1} className="sticky top-0 z-20 flex h-9 border-b border-border-2 bg-bg-1">
          <div role="columnheader" className="sticky left-0 z-10 flex shrink-0 items-center justify-end border-r border-border-1 bg-bg-1 px-2 text-[11px] text-fg-3" style={{ width: NUMBER_WIDTH }}>
            #
          </div>
          {headers.map((h, i) => {
            const c = columns[i];
            if (!c) return null;
            const s = sort.find((x) => x.column === c.name);
            return (
              <div
                key={h.id}
                role="columnheader"
                aria-sort={s ? (s.desc ? 'descending' : 'ascending') : 'none'}
                className="group/h relative flex shrink-0 items-center gap-1 border-r border-border-1 pr-1"
                style={{ width: h.getSize() }}
                data-column={c.name}
              >
                <button
                  type="button"
                  disabled={!onSort}
                  onClick={() => onSort?.(c.name)}
                  aria-label={t('explorer.sheet.sortBy', { column: c.name })}
                  className={cx('flex h-full min-w-0 flex-1 items-center gap-1.5 px-2.5 text-left text-xs font-medium', s ? 'text-fg-1' : 'text-fg-2 hover:text-fg-1', alignsRight(c.kind) && 'flex-row-reverse text-right')}
                >
                  {c.primaryKey ? <KeyRound size={12} aria-hidden className="shrink-0 text-warn" /> : <KindIcon kind={c.kind} className="shrink-0 text-fg-3" />}
                  <span className="num truncate">{c.name}</span>
                  {s && (s.desc ? <ArrowDown size={12} className="shrink-0 text-accent" aria-hidden /> : <ArrowUp size={12} className="shrink-0 text-accent" aria-hidden />)}
                </button>
                {onFilter && (
                  <button
                    type="button"
                    onClick={() => onFilter(c.name)}
                    aria-label={t('explorer.sheet.filterBy', { column: c.name })}
                    className="grid size-6 shrink-0 place-items-center rounded-sm text-fg-3 opacity-0 hover:bg-hover hover:text-fg-1 focus-visible:opacity-100 group-hover/h:opacity-100"
                  >
                    <Filter size={11} aria-hidden />
                  </button>
                )}
                <span
                  role="separator"
                  aria-orientation="vertical"
                  onMouseDown={h.getResizeHandler()}
                  onTouchStart={h.getResizeHandler()}
                  className="absolute top-0 -right-1 z-10 h-full w-2 cursor-col-resize select-none"
                />
              </div>
            );
          })}
        </div>
        <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
          {items.map((item) => {
            const r = row(item.index);
            return (
              <div
                key={item.key}
                role="row"
                aria-rowindex={item.index + 2}
                className={cx('absolute top-0 left-0 flex w-full border-b border-border-1', item.index % 2 === 1 && 'bg-bg-0/25', selected?.row === item.index && 'bg-hover')}
                style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}
                data-row={item.index}
              >
                <div role="rowheader" className="num sticky left-0 z-10 flex shrink-0 items-center justify-end border-r border-border-1 bg-bg-1 px-2 text-[11px] text-fg-3" style={{ width: NUMBER_WIDTH }}>
                  {item.index + 1}
                </div>
                {columns.map((c, ci) => {
                  const cell = r?.cells[ci];
                  const active = selected?.row === item.index && selected.col === ci;
                  return (
                    <div
                      key={c.name}
                      role="gridcell"
                      aria-selected={active}
                      onClick={() => onSelect({ row: item.index, col: ci })}
                      onDoubleClick={() => onOpen?.({ row: item.index, col: ci })}
                      className={cx(
                        'flex shrink-0 items-center overflow-hidden border-r border-border-1 px-2.5 text-[12.5px]',
                        active && 'relative z-[1] outline outline-2 -outline-offset-2 outline-info',
                        alignsRight(c.kind, cell) && 'justify-end',
                      )}
                      style={{ width: widths[ci] }}
                    >
                      {cell ? <CellView cell={cell} kind={c.kind} /> : <span className="block h-2.5 w-3/5 rounded-full bg-hover" aria-hidden />}
                    </div>
                  );
                })}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}

/** One cell of the sheet: typed, never only colour (NULL and BLOB carry text). */
export function CellView({ cell, kind }: { cell: ExplorerCellDto; kind: ColumnKind | undefined }): ReactNode {
  const { t } = useTranslation();
  const locale = useLocale();
  switch (cell.kind) {
    case 'null':
      return <span className="rounded-[4px] bg-hover px-1.5 py-px text-[10px] font-medium tracking-wide text-fg-3">{t('explorer.sheet.null')}</span>;
    case 'blob':
      return (
        <span className={cx('inline-flex min-w-0 items-center gap-1.5 text-xs', cell.mime ? 'text-info' : 'text-fg-2')}>
          {cell.mime ? <ImageIcon size={12} aria-hidden /> : <Binary size={12} aria-hidden />}
          <span className="truncate">{t(cell.mime ? 'explorer.sheet.image' : 'explorer.sheet.blob', { size: formatBytes(cell.size, locale) })}</span>
        </span>
      );
    case 'integer':
    case 'real':
      if (kind === 'boolean') return <span className={cx('num text-xs', cell.value === '1' ? 'text-ok' : 'text-fg-3')}>{cell.value === '1' ? '✓ 1' : '✗ 0'}</span>;
      return <span className="num truncate text-fg-1">{cell.value}</span>;
    case 'text': {
      const text = cellText(cell);
      if ((kind === 'date' || kind === 'dateTime') && isZeroDate(text)) return <span className="num truncate text-warn">{text}</span>;
      const mono = kind === 'json' || kind === 'decimal' || kind === 'date' || kind === 'dateTime' || kind === 'time' || kind === 'uuid' || kind === 'array';
      return (
        <span className={cx('truncate', mono ? 'num text-fg-1' : 'text-fg-1', kind === 'json' && 'text-fg-2', kind === 'enum' && 'rounded-full bg-hover px-2 text-xs')}>
          {text}
          {cell.fullLength !== undefined && <span className="text-fg-3">{t('explorer.sheet.truncated')}</span>}
        </span>
      );
    }
  }
}
