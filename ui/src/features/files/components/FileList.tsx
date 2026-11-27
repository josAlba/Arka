/**
 * One folder of the server (SDD §14.12): list or grid, folders first, selection with ⇧ / ⌘,
 * the keyboard (arrows, Intro opens, Espacio = vista rápida, Supr elimina, F2 renombra,
 * ⌫ sube) and a menu per entry. Folder rows are drop targets (`data-drop-dir`).
 */
import { File, FileCode2, FileImage, FileText, Folder, FolderOpen, Link2, MoreHorizontal } from 'lucide-react';
import { useRef, type KeyboardEvent, type MouseEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Menu, type MenuItem } from '@/design-system/primitives';
import type { FileEntryDto } from '@/lib/contracts-files';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { languageOf } from '../model/languages';
import { permissions } from '../model/paths';

export type ViewMode = 'list' | 'grid';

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

  const focusRow = (path: string) => {
    props.onFocus(path);
    container.current?.querySelector<HTMLElement>(`[data-path="${CSS.escape(path)}"]`)?.focus();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    const i = entries.findIndex((x) => x.path === focused);
    const current = entries[i];
    const step = view === 'grid' ? 4 : 1;
    if (e.key === 'ArrowDown' || (view === 'grid' && e.key === 'ArrowRight')) {
      e.preventDefault();
      const next = entries[Math.min(entries.length - 1, i + (e.key === 'ArrowDown' ? step : 1))];
      if (next) {
        focusRow(next.path);
        props.onSelect(next.path, e.shiftKey ? 'range' : 'only');
      }
    } else if (e.key === 'ArrowUp' || (view === 'grid' && e.key === 'ArrowLeft')) {
      e.preventDefault();
      const prev = entries[Math.max(0, i - (e.key === 'ArrowUp' ? step : 1))];
      if (prev) {
        focusRow(prev.path);
        props.onSelect(prev.path, e.shiftKey ? 'range' : 'only');
      }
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
      tabIndex: focused === entry.path || (focused === null && entry === entries[0]) ? 0 : -1,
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
        <div {...common} className={`group relative flex flex-col items-center gap-1.5 rounded-md p-3 text-center outline-none focus-visible:ring-2 focus-visible:ring-accent ${tone}`}>
          <Icon size={30} strokeWidth={1.5} aria-hidden className={entry.kind === 'directory' ? 'text-info' : 'text-fg-2'} />
          <span className="line-clamp-2 w-full break-all text-xs">{entry.name}</span>
          <span className="num text-[11px] text-fg-3">{entry.kind === 'directory' ? t('list.folder') : formatBytes(entry.size, locale)}</span>
          <span className="absolute top-1 right-1">{menu}</span>
        </div>
      );
    }
    return (
      <div {...common} className={`group grid ${cols} items-center gap-3 rounded-sm px-3 py-1.5 text-sm outline-none focus-visible:ring-2 focus-visible:ring-accent ${tone}`}>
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
    <div ref={container} role="grid" aria-label={t('list.label', { path: props.dir })} aria-multiselectable onKeyDown={onKeyDown} className={view === 'grid' ? 'grid grid-cols-[repeat(auto-fill,minmax(120px,1fr))] gap-1 p-3' : 'flex flex-col px-2 py-1'}>
      {view === 'list' && (
        <div role="row" className={`sticky top-0 z-[1] grid ${cols} gap-3 border-b border-border-1 bg-bg-0/95 px-3 py-1.5 text-[11px] font-medium tracking-wide text-fg-3 uppercase backdrop-blur`}>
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
      )}
      {entries.map(row)}
    </div>
  );
}
