/**
 * One folder of the server (SDD §14.12): list or grid, folders first, selection with ⇧ / ⌘,
 * the keyboard (arrows, Intro opens, Espacio = vista rápida, Supr elimina, F2 renombra,
 * ⌫ sube) and a menu per entry. Folder rows are drop targets (`data-drop-dir`).
 *
 * Both views are virtualized (TanStack Virtual): a folder with tens of thousands of entries
 * only renders the rows around the viewport. The list owns its scroll element; in grid view
 * the columns are derived from the measured width and whole rows are virtualized.
 */
import { defaultRangeExtractor, useVirtualizer, type Range } from '@tanstack/react-virtual';
import { File, FileCode2, FileImage, FileText, Folder, FolderOpen, Link2, MoreHorizontal } from 'lucide-react';
import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Menu, type MenuItem } from '@/design-system/primitives';
import type { FileEntryDto } from '@/lib/contracts-files';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { languageOf } from '../model/languages';
import { permissions } from '../model/paths';

export type ViewMode = 'list' | 'grid';

/** Fixed height of a list row (`h-8`), in pixels. */
const LIST_ROW_H = 32;
/** Grid card height: the card content is clamped so every row measures the same. */
const GRID_ROW_H = 116;
/** Minimum grid column width, matching the old `minmax(120px, 1fr)` template. */
const GRID_MIN_COL = 120;
const GRID_GAP = 4;
const GRID_PAD = 12;
/** Rows rendered outside the viewport to keep fast scrolling smooth. */
const OVERSCAN = 10;

function iconOf(entry: FileEntryDto) {
  if (entry.kind === 'directory') return Folder;
  if (entry.kind === 'symlink') return Link2;
  if (/\.(png|jpe?g|gif|webp|svg|avif|ico)$/i.test(entry.name)) return FileImage;
  const lang = languageOf(entry.name);
  if (lang === 'markdown' || lang === 'plain') return /\.(txt|log|md)$/i.test(entry.name) ? FileText : File;
  return FileCode2;
}

export interface FileListProps {
  dir: string;
  entries: FileEntryDto[];
  view: ViewMode;
  /** Narrow (the editor is open): only the name, the size and the menu. */
  compact?: boolean;
  selected: ReadonlySet<string>;
  focused: string | null;
  dropDir: string | null;
  onSelect(path: string, mode: 'only' | 'toggle' | 'range'): void;
  onFocus(path: string): void;
  onOpen(entry: FileEntryDto): void;
  onQuickLook(entry: FileEntryDto): void;
  onDelete(): void;
  onRename(entry: FileEntryDto): void;
  onUp(): void;
  menu(entry: FileEntryDto): MenuItem[];
}

export function FileList(props: FileListProps) {
  const { t } = useTranslation('files');
  const locale = useLocale();
  const { entries, selected, focused, dropDir, view, compact = false } = props;
  const cols = compact ? 'grid-cols-[minmax(0,1fr)_80px_28px]' : 'grid-cols-[minmax(0,1fr)_96px_150px_92px_92px_28px]';
  const container = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const pendingFocus = useRef<string | null>(null);
  const [columns, setColumns] = useState(1);

  // The grid repeats as many 120px columns as fit; observing the scroll element keeps it in
  // sync with the panel (compact mode, the editor sidebar or a resized window).
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => {
      const width = Math.max(0, el.clientWidth - GRID_PAD * 2);
      setColumns(Math.max(1, Math.floor((width + GRID_GAP) / (GRID_MIN_COL + GRID_GAP))));
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const lanes = view === 'grid' ? columns : 1;
  const rowCount = view === 'grid' ? Math.ceil(entries.length / lanes) : entries.length;
  // The roving tab stop: the focused entry, or the first one when none (or a stale one) is.
  const focusedIndex = entries.findIndex((x) => x.path === focused);
  const tabIndexEntry = focusedIndex < 0 ? 0 : focusedIndex;
  const pinnedRow = entries.length > 0 ? (view === 'grid' ? Math.floor(tabIndexEntry / lanes) : tabIndexEntry) : -1;
  // The row with the tab stop is always mounted, even far outside the overscan: unmounting
  // it would drop the DOM focus to <body> (the keyboard would stop working) and Tab would
  // skip the list.
  const rangeExtractor = (range: Range) => {
    const rows = defaultRangeExtractor(range);
    if (pinnedRow < 0 || rows.includes(pinnedRow)) return rows;
    return [...rows, pinnedRow].sort((a, b) => a - b);
  };

  // TanStack Virtual returns a mutable instance; it is used only during render here.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => (view === 'grid' ? GRID_ROW_H : LIST_ROW_H),
    getItemKey: (i) => (view === 'grid' ? `row-${i}` : (entries[i]?.path ?? i)),
    overscan: OVERSCAN,
    rangeExtractor,
    initialRect: { width: 1000, height: 600 },
    scrollMargin: view === 'grid' ? GRID_PAD : 0,
  });
  const virtualItems = virtualizer.getVirtualItems();

  // A new folder starts at the top (the previous scroll offset would point into the void).
  useEffect(() => {
    virtualizer.scrollToOffset(0);
  }, [props.dir, virtualizer]);

  // Keyboard moves mark the destination; once the virtualizer has mounted that row, focus it.
  useEffect(() => {
    const path = pendingFocus.current;
    if (!path) return;
    const el = container.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`);
    if (!el) return;
    pendingFocus.current = null;
    el.focus({ preventScroll: true });
  }, [focused, virtualItems]);

  const rowIndex = (index: number) => (view === 'grid' ? Math.floor(index / lanes) : index);

  const moveTo = (index: number, shiftKey: boolean) => {
    const next = entries[Math.max(0, Math.min(entries.length - 1, index))];
    if (!next) return;
    if (next.path !== focused) pendingFocus.current = next.path;
    virtualizer.scrollToIndex(rowIndex(index), { align: 'auto' });
    props.onFocus(next.path);
    props.onSelect(next.path, shiftKey ? 'range' : 'only');
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const i = entries.findIndex((x) => x.path === focused);
    const current = entries[i];
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      moveTo(i < 0 ? 0 : i + lanes, e.shiftKey);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      moveTo(i < 0 ? 0 : i - lanes, e.shiftKey);
    } else if (view === 'grid' && e.key === 'ArrowRight') {
      e.preventDefault();
      moveTo(i < 0 ? 0 : i + 1, e.shiftKey);
    } else if (view === 'grid' && e.key === 'ArrowLeft') {
      e.preventDefault();
      moveTo(i < 0 ? 0 : i - 1, e.shiftKey);
    } else if (e.key === 'Home') {
      e.preventDefault();
      moveTo(0, e.shiftKey);
    } else if (e.key === 'End') {
      e.preventDefault();
      moveTo(entries.length - 1, e.shiftKey);
    } else if (e.key === 'Enter' && current) {
      e.preventDefault();
      props.onOpen(current);
    } else if (e.key === ' ' && current) {
      e.preventDefault();
      props.onQuickLook(current);
    } else if ((e.key === 'Delete' || (e.key === 'Backspace' && (e.metaKey || e.ctrlKey))) && selected.size > 0) {
      e.preventDefault();
      props.onDelete();
    } else if (e.key === 'Backspace') {
      e.preventDefault();
      props.onUp();
    } else if (e.key === 'F2' && current) {
      e.preventDefault();
      props.onRename(current);
    }
  };

  const click = (e: MouseEvent, entry: FileEntryDto) => {
    props.onFocus(entry.path);
    props.onSelect(entry.path, e.shiftKey ? 'range' : e.metaKey || e.ctrlKey ? 'toggle' : 'only');
  };

  const row = (entry: FileEntryDto) => {
    const Icon = entry.kind === 'directory' && dropDir === entry.path ? FolderOpen : iconOf(entry);
    const isSel = selected.has(entry.path);
    const isDrop = entry.kind === 'directory' && dropDir === entry.path;
    const common = {
      key: entry.path,
      role: 'row' as const,
      tabIndex: entry === entries[tabIndexEntry] ? 0 : -1,
      'aria-selected': isSel,
      'data-path': entry.path,
      'data-testid': `entry-${entry.name}`,
      ...(entry.kind === 'directory' ? { 'data-drop-dir': entry.path } : {}),
      onClick: (e: MouseEvent) => click(e, entry),
      onDoubleClick: () => props.onOpen(entry),
      onFocus: () => props.onFocus(entry.path),
    };
    const menu = (
      <Menu
        align="end"
        trigger={
          <button
            type="button"
            aria-label={t('menu.actions', { name: entry.name })}
            className="grid size-6 place-items-center rounded-[5px] text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 hover:bg-hover hover:text-fg-1 data-[state=open]:opacity-100"
            onClick={(e) => e.stopPropagation()}
          >
            <MoreHorizontal size={14} aria-hidden />
          </button>
        }
        items={props.menu(entry)}
      />
    );
    const tone = isDrop ? 'bg-tint-info ring-1 ring-info' : isSel ? 'bg-[color-mix(in_oklab,var(--info)_16%,transparent)]' : 'hover:bg-hover';
    if (view === 'grid') {
      return (
        <div
          {...common}
          className={`group relative flex h-full min-h-0 flex-col items-center gap-1.5 overflow-hidden rounded-md p-3 text-center outline-none focus-visible:ring-2 focus-visible:ring-accent ${tone}`}
        >
          <Icon size={30} strokeWidth={1.5} aria-hidden className={entry.kind === 'directory' ? 'shrink-0 text-info' : 'shrink-0 text-fg-2'} />
          <span className="line-clamp-2 w-full break-all text-xs">{entry.name}</span>
          <span className="num text-[11px] text-fg-3">{entry.kind === 'directory' ? t('list.folder') : formatBytes(entry.size, locale)}</span>
          <span className="absolute top-1 right-1">{menu}</span>
        </div>
      );
    }
    return (
      <div {...common} className={`group grid h-8 ${cols} items-center gap-3 rounded-sm px-3 text-sm outline-none focus-visible:ring-2 focus-visible:ring-accent ${tone}`}>
        <span role="cell" className="flex min-w-0 items-center gap-2.5">
          <Icon size={16} aria-hidden className={entry.kind === 'directory' ? 'shrink-0 text-info' : 'shrink-0 text-fg-3'} />
          <span className="truncate" title={entry.symlinkTarget ? t('list.link', { target: entry.symlinkTarget }) : entry.name}>
            {entry.name}
          </span>
        </span>
        <span role="cell" className="num text-right text-xs text-fg-2">{entry.kind === 'file' ? formatBytes(entry.size, locale) : '—'}</span>
        {!compact && (
          <>
            <span role="cell" className="num text-xs text-fg-2">{entry.modifiedAt ? formatDateTime(entry.modifiedAt, locale) : '—'}</span>
            <span role="cell" className="num text-xs text-fg-3">{permissions(entry.mode)}</span>
            <span role="cell" className="num truncate text-xs text-fg-3">{entry.owner ?? ''}</span>
          </>
        )}
        <span role="cell">{menu}</span>
      </div>
    );
  };

  return (
    <div
      ref={container}
      role="grid"
      aria-label={t('list.label', { path: props.dir })}
      aria-multiselectable
      aria-rowcount={entries.length + (view === 'list' ? 1 : 0)}
      onKeyDown={onKeyDown}
      className="flex h-full min-h-0 flex-col"
    >
      {view === 'list' && (
        <div className="shrink-0 px-2 pt-1">
          <div role="row" className={`grid ${cols} items-center gap-3 border-b border-border-1 px-3 py-1.5 text-[11px] font-medium tracking-wide text-fg-3 uppercase`}>
            <span role="columnheader">{t('list.name')}</span>
            <span role="columnheader" className="text-right">{t('list.size')}</span>
            {!compact && (
              <>
                <span role="columnheader">{t('list.modified')}</span>
                <span role="columnheader">{t('list.permissions')}</span>
                <span role="columnheader">{t('list.owner')}</span>
              </>
            )}
            <span role="columnheader" />
          </div>
        </div>
      )}
      {/* The scroll padding lives on the element that scrolls: a focused row never hides under the run dock. */}
      <div
        ref={scrollRef}
        className={`min-h-0 flex-1 overflow-auto overscroll-contain ${view === 'grid' ? 'pb-3' : ''}`}
        data-testid="file-list-scroll"
        style={{ scrollPaddingBottom: 'var(--dock-h, 0px)' }}
      >
        <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
          {virtualItems.map((vi) => {
            if (view === 'grid') {
              const start = vi.index * lanes;
              return (
                <div
                  key={vi.key}
                  role="presentation"
                  data-index={vi.index}
                  className="absolute inset-x-0 top-0 grid gap-1 px-3 pb-1"
                  style={{ transform: `translateY(${vi.start}px)`, height: GRID_ROW_H, gridTemplateColumns: `repeat(${lanes}, minmax(0, 1fr))` }}
                >
                  {entries.slice(start, start + lanes).map(row)}
                </div>
              );
            }
            const entry = entries[vi.index];
            if (!entry) return null;
            return (
              <div key={vi.key} role="presentation" data-index={vi.index} className="absolute inset-x-0 top-0 px-2" style={{ transform: `translateY(${vi.start}px)` }}>
                {row(entry)}
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
