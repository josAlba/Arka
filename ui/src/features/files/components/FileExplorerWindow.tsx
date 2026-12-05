/**
 * The file explorer of a server (SDD §14.12): a near full-screen workspace over the app.
 * Header with the server and the access (with its transit lock); a sidebar of places; the
 * path bar, filter and actions; the folder (drop files from the Finder / Explorer onto it or
 * onto a folder row); the transfer queue; and, when files are open, the editor.
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import {
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  ArrowUpDown,
  Copy,
  Download,
  Eye,
  FolderOpen,
  FolderPlus,
  FolderTree,
  GitBranch,
  History,
  House,
  LayoutGrid,
  List,
  ListPlus,
  Lock,
  LockOpen,
  PencilLine,
  RefreshCw,
  Search,
  Server,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useCallback, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, IconButton, Segmented, TextInput, Tooltip, type MenuItem } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { FileAccessKind, FileEntryDto, FilePlaceDto, TextFileDto, UploadItemDto } from '@/lib/contracts-files';
import { securityKey, transitAttr } from '@/lib/transit';
import { getBackend, useSchematic } from '@/lib/ipc';
import { ARKAIGNORE } from '@/lib/ignore';
import { ignorePath, useCreateRemoteFolder, useDeleteRemotePaths, useDownload, useFileExplorer, useRemoteDir, useRenameRemotePath, useTransfersLive, useUpload, useWriteIgnoreFile } from '@/lib/ipc-files';
import { IdentityMark } from '@/shell/IdentityMark';
import { useToasts } from '@/shell/toasts';
import { useCatalogUi } from '@/features/catalog/store';
import { navigate } from '@/app/router';
import { fileErrorText } from '../model/errors';
import { looksTextual } from '../model/languages';
import { crumbs, nameOf, normalizePath, parentOf } from '../model/paths';
import { useFileDrop } from '../hooks/useFileDrop';
import { useFilesUi } from '../store';
import { useRepositoryPlaces } from '@/features/git/entry';
import { DeleteDialog, NameDialog, UploadDialog } from './Dialogs';
import { EditorPane } from './EditorPane';
import { FileList, type ViewMode } from './FileList';
import { TransfersPanel } from './TransfersPanel';
import { VersionsDialog } from './VersionsDialog';

const PLACE_ICON = { root: Server, home: House, web: FolderTree, plan: History, repository: GitBranch, folder: FolderOpen } as const;

export function FileExplorerWindow() {
  const { reduced } = useMotionPreference();
  const target = useFilesUi((s) => s.target);
  const close = useFilesUi((s) => s.close);
  const tabs = useFilesUi((s) => s.tabs);
  const dirty = tabs.some((x) => x.dirty);
  const [confirmClose, setConfirmClose] = useState(false);
  const { t } = useTranslation('files');
  const onClose = () => (dirty ? setConfirmClose(true) : close());
  return (
    <RadixDialog.Root open={target !== null} onOpenChange={(o) => !o && onClose()}>
      <AnimatePresence>
        {target !== null && (
          <RadixDialog.Portal forceMount>
            <RadixDialog.Overlay asChild forceMount>
              <motion.div className="fixed inset-0 z-40 bg-[var(--scrim)] backdrop-blur-[2px]" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={reduced ? reducedPreset : quick} />
            </RadixDialog.Overlay>
            <RadixDialog.Content
              asChild
              forceMount
              aria-describedby={undefined}
              onOpenAutoFocus={(e) => {
                e.preventDefault();
                (e.currentTarget as HTMLElement | null)?.focus();
              }}
              onEscapeKeyDown={(e) => {
                const el = e.target instanceof Element ? e.target : null;
                if (el?.closest('.cm-editor, [role="menu"], input, [role="dialog"] [role="dialog"]')) e.preventDefault();
              }}
            >
              <motion.div
                tabIndex={-1}
                className="fixed inset-3 z-40 flex flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none"
                initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 12 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.99, y: 6 }}
                transition={reduced ? reducedPreset : spring.soft}
                data-testid="files-window"
              >
                <Workspace key={`${target.serverId}`} serverId={target.serverId} onClose={onClose} />
                {confirmClose && (
                  <div role="alertdialog" aria-label={t('editor.unsaved')} className="absolute inset-x-0 top-0 z-50 flex items-center gap-3 border-b border-border-1 bg-tint-warn px-5 py-3 text-sm">
                    <span className="flex-1">{t('editor.closeUnsaved', { name: tabs.filter((x) => x.dirty).map((x) => x.name).join(', ') })}</span>
                    <Button size="sm" variant="ghost" onClick={() => setConfirmClose(false)}>
                      {t('upload.cancel')}
                    </Button>
                    <Button size="sm" variant="dangerSolid" onClick={() => { setConfirmClose(false); close(); }}>
                      {t('editor.discard')}
                    </Button>
                  </div>
                )}
              </motion.div>
            </RadixDialog.Content>
          </RadixDialog.Portal>
        )}
      </AnimatePresence>
    </RadixDialog.Root>
  );
}

type Dialogs =
  | { kind: 'folder' }
  | { kind: 'rename'; entry: FileEntryDto }
  | { kind: 'delete'; entries: FileEntryDto[] }
  | { kind: 'upload'; dir: string; items: UploadItemDto[] }
  | { kind: 'versions'; entry: FileEntryDto }
  | { kind: 'quickLook'; entry: FileEntryDto; file: TextFileDto | null }
  | null;

function Workspace({ serverId, onClose }: { serverId: string; onClose(): void }) {
  const { t } = useTranslation('files');
  const { t: tt } = useTranslation();
  const toast = useToasts((s) => s.push);
  const requested = useFilesUi((s) => s.target);
  const seq = useFilesUi((s) => s.seq);
  const openTab = useFilesUi((s) => s.openTab);
  const hasTabs = useFilesUi((s) => s.tabs.length > 0);
  const transfersOpen = useFilesUi((s) => s.transfersOpen);
  const setTransfersOpen = useFilesUi((s) => s.setTransfersOpen);
  const activeTransfers = useTransfersLive((s) => s.transfers.filter((x) => x.state === 'running' || x.state === 'queued').length);
  const explorer = useFileExplorer(serverId);
  // The repositories Arka knows on this server (SDD §6.14).
  const repositoryPlaces = useRepositoryPlaces(serverId);
  const schematic = useSchematic();
  const node = schematic.data?.servers.find((s) => s.id === serverId);
  const [access, setAccess] = useState<FileAccessKind | null>(requested?.access ?? null);
  const [history, setHistory] = useState<{ stack: string[]; at: number }>({ stack: [], at: -1 });
  const path = history.stack[history.at] ?? null;
  const [filter, setFilter] = useState('');
  const [view, setView] = useState<ViewMode>('list');
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [anchor, setAnchor] = useState<string | null>(null);
  const [focused, setFocused] = useState<string | null>(null);
  const [editingPath, setEditingPath] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialogs>(null);
  const effectiveAccess = access ?? explorer.data?.defaultAccess ?? null;

  const go = useCallback((next: string) => {
    setHistory((h) => (h.stack[h.at] === next ? h : { stack: [...h.stack.slice(0, h.at + 1), next], at: h.at + 1 }));
    setSelected(new Set());
    setFilter('');
    setFocused(null);
  }, []);

  // Where it opens: the requested folder, else the default of the server (again on each `open`).
  const start = requested?.path ?? explorer.data?.startPath;
  const startKey = `${seq}|${start ?? ''}`;
  const [openedKey, setOpenedKey] = useState('');
  if (start && openedKey !== startKey) {
    setOpenedKey(startKey);
    setHistory((h) => (h.stack[h.at] === start ? h : { stack: [...h.stack.slice(0, h.at + 1), start], at: h.at + 1 }));
    if (requested?.access) setAccess(requested.access);
  }

  const listing = useRemoteDir(effectiveAccess && path ? { serverId, access: effectiveAccess, path } : null);
  const entries = useMemo(() => {
    const all = listing.data?.entries ?? [];
    const f = filter.trim().toLowerCase();
    return f ? all.filter((e) => e.name.toLowerCase().includes(f)) : all;
  }, [listing.data, filter]);

  const createFolder = useCreateRemoteFolder();
  const rename = useRenameRemotePath();
  const remove = useDeleteRemotePaths();
  const upload = useUpload();
  const download = useDownload();
  const writeIgnore = useWriteIgnoreFile();
  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) });

  /** "Nuevo .arkaignore" (SDD §6.3.2): creates it (never over an existing one) and opens it. */
  const newIgnore = (dir: string) => {
    if (!effectiveAccess || writeIgnore.isPending) return;
    const access = effectiveAccess;
    writeIgnore.mutate(
      { serverId, access, dir, content: t('ignore.starter') },
      {
        onSuccess: (outcome) => {
          if (outcome.outcome === 'saved') toast({ tone: 'ok', text: t('ignore.created', { dir }) });
          openTab({ serverId, access, path: ignorePath(dir), name: ARKAIGNORE });
        },
        onError: fail,
      },
    );
  };
  const hasIgnore = (listing.data?.entries ?? []).some((e) => e.kind === 'file' && e.name === ARKAIGNORE);

  const submitUpload = (dir: string, items: { localPath: string; conflict: 'overwrite' | 'skip' | 'keepBoth' }[]) => {
    if (!effectiveAccess) return;
    upload.mutate(
      { request: { serverId, access: effectiveAccess, remoteDir: dir, items } },
      {
        onSuccess: (ids) => {
          setDialog(null);
          setTransfersOpen(true);
          toast({ tone: 'neutral', text: t('upload.queued', { count: ids.length }) });
        },
        onError: fail,
      },
    );
  };

  const startUpload = async (dir: string, localPaths: string[]) => {
      if (!effectiveAccess || localPaths.length === 0) return;
      try {
        const preview = await getBackend().previewUpload({ serverId, access: effectiveAccess, remoteDir: dir, localPaths });
        if (preview.items.some((i) => i.exists)) setDialog({ kind: 'upload', dir, items: preview.items });
        else submitUpload(dir, preview.items.map((i) => ({ localPath: i.localPath, conflict: 'overwrite' as const })));
      } catch (e) {
        fail(e);
      }
  };
  const drop = useFileDrop(effectiveAccess !== null && path !== null, startUpload);

  const open = (entry: FileEntryDto) => {
    if (entry.kind === 'directory') go(entry.path);
    else if (effectiveAccess) {
      if (looksTextual(entry.name)) openTab({ serverId, access: effectiveAccess, path: entry.path, name: entry.name });
      else void quickLook(entry);
    }
  };
  const quickLook = async (entry: FileEntryDto) => {
    if (entry.kind === 'directory' || !effectiveAccess) return;
    setDialog({ kind: 'quickLook', entry, file: null });
    try {
      const file = await getBackend().openTextFile({ serverId, access: effectiveAccess, path: entry.path });
      setDialog((d) => (d?.kind === 'quickLook' && d.entry.path === entry.path ? { ...d, file } : d));
    } catch (e) {
      setDialog(null);
      fail(e);
    }
  };
  const doDownload = (paths: string[]) => {
    if (!effectiveAccess) return;
    download.mutate(
      { serverId, access: effectiveAccess, paths },
      {
        onSuccess: (ids) => {
          if (ids.length === 0) return;
          setTransfersOpen(true);
          toast({ tone: 'neutral', text: t('download.queued', { count: ids.length }) });
        },
        onError: fail,
      },
    );
  };

  const select = (p: string, mode: 'only' | 'toggle' | 'range') => {
    setSelected((prev) => {
      if (mode === 'only') return new Set([p]);
      if (mode === 'toggle') {
        const next = new Set(prev);
        if (next.has(p)) next.delete(p);
        else next.add(p);
        return next;
      }
      const from = entries.findIndex((e) => e.path === (anchor ?? p));
      const to = entries.findIndex((e) => e.path === p);
      const [a, b] = from < to ? [from, to] : [to, from];
      return new Set(entries.slice(Math.max(0, a), b + 1).map((e) => e.path));
    });
    if (mode !== 'range') setAnchor(p);
  };
  const selectedEntries = entries.filter((e) => selected.has(e.path));

  const menu = (entry: FileEntryDto): MenuItem[] => {
    const many = selected.has(entry.path) && selected.size > 1 ? selectedEntries : [entry];
    return [
      { key: 'open', label: entry.kind === 'directory' ? t('menu.open') : looksTextual(entry.name) ? t('menu.edit') : t('menu.open'), icon: <PencilLine size={14} />, onSelect: () => open(entry) },
      ...(entry.kind === 'file' ? [{ key: 'look', label: t('menu.quickLook'), icon: <Eye size={14} />, onSelect: () => void quickLook(entry) }] : []),
      { key: 'download', label: t('menu.download'), icon: <Download size={14} />, onSelect: () => doDownload(many.map((e) => e.path)) },
      ...(entry.kind === 'directory' ? [{ key: 'ignore', label: t('ignore.newFile'), icon: <ListPlus size={14} />, onSelect: () => newIgnore(entry.path) }] : []),
      ...(entry.kind === 'file' ? [{ key: 'versions', label: t('menu.versions'), icon: <History size={14} />, onSelect: () => setDialog({ kind: 'versions', entry }) }] : []),
      { key: 'rename', label: t('menu.rename'), icon: <PencilLine size={14} />, onSelect: () => setDialog({ kind: 'rename', entry }), separatorBefore: true },
      {
        key: 'copy',
        label: t('menu.copyPath'),
        icon: <Copy size={14} />,
        onSelect: () => {
          void navigator.clipboard?.writeText(entry.path);
          toast({ tone: 'neutral', text: t('toast.pathCopied') });
        },
      },
      { key: 'delete', label: t('menu.delete'), icon: <Trash2 size={14} />, danger: true, separatorBefore: true, onSelect: () => setDialog({ kind: 'delete', entries: many }) },
    ];
  };

  const title = t('window.title', { server: explorer.data?.serverName ?? node?.name ?? '' });
  const accessInfo = explorer.data?.accesses.find((a) => a.kind === effectiveAccess);
  const crumbList = path ? crumbs(path) : [];
  const dropDir = drop.over?.dir ?? null;

  return (
    <>
      <header className="flex shrink-0 items-center gap-3 border-b border-border-1 px-5 py-3">
        {node && <IdentityMark identity={node.identity} accesses={node.accesses} size={30} />}
        <div className="min-w-0 flex-1">
          <RadixDialog.Title className="truncate text-base font-semibold">{title}</RadixDialog.Title>
          <p className="num truncate text-xs text-fg-3">{node?.host ?? ''}</p>
        </div>
        {explorer.data && explorer.data.accesses.length > 1 && effectiveAccess && (
          <Segmented
            size="sm"
            label={t('window.access')}
            value={effectiveAccess}
            onChange={(a) => {
              setAccess(a);
              setSelected(new Set());
            }}
            options={explorer.data.accesses.map((a) => ({ value: a.kind, label: tt(`access.${a.kind}`) }))}
          />
        )}
        {accessInfo?.transit && (
          <Tooltip content={`${tt(securityKey(accessInfo.transit))} · ${tt(`schematic.transit.channel.${accessInfo.transit.channel}`)}`}>
            <span role="img" tabIndex={0} aria-label={tt(securityKey(accessInfo.transit))} className="grid size-7 place-items-center rounded-full bg-hover text-fg-2" data-transit={transitAttr(accessInfo.transit)}>
              {accessInfo.transit.security === 'verified' ? (
                <Lock size={13} aria-hidden />
              ) : accessInfo.transit.security === 'unverified' ? (
                <Lock size={13} aria-hidden className="text-warn" />
              ) : (
                <LockOpen size={13} aria-hidden className="text-warn" />
              )}
            </span>
          </Tooltip>
        )}
        <Button size="sm" variant={transfersOpen ? 'secondary' : 'ghost'} icon={<ArrowUpDown size={14} />} onClick={() => setTransfersOpen(!transfersOpen)} aria-pressed={transfersOpen}>
          {t('toolbar.transfers')}
          {activeTransfers > 0 && <span className="num ml-1 rounded-full bg-accent px-1.5 text-[11px] text-accent-fg">{activeTransfers}</span>}
        </Button>
        <IconButton label={t('window.close')} icon={<X size={16} />} onClick={onClose} />
      </header>
      <div className="flex min-h-0 flex-1">
        <nav aria-label={t('window.places')} className="flex w-[200px] shrink-0 flex-col gap-0.5 overflow-y-auto border-r border-border-1 p-2">
          <p className="px-2 pt-1 pb-1.5 text-[11px] font-medium tracking-wide text-fg-3 uppercase">{t('window.places')}</p>
          {[...(explorer.data?.places ?? []), ...repositoryPlaces].map((place: FilePlaceDto) => {
            const Icon = PLACE_ICON[place.kind];
            const active = path === place.path;
            return (
              <button
                key={`${place.kind}:${place.path}`}
                type="button"
                onClick={() => go(place.path)}
                aria-current={active ? 'location' : undefined}
                title={place.path}
                className={`flex items-center gap-2 rounded-sm px-2 py-1.5 text-left text-sm ${active ? 'bg-hover text-fg-1' : 'text-fg-2 hover:bg-hover hover:text-fg-1'}`}
              >
                <Icon size={14} aria-hidden className="shrink-0 text-fg-3" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate">{place.label}</span>
                  {place.kind !== 'root' && place.label !== place.path && <span className="num block truncate text-[11px] text-fg-3">{place.path}</span>}
                </span>
              </button>
            );
          })}
        </nav>
        <section className={`flex min-w-0 flex-col ${hasTabs ? 'w-[46%] shrink-0' : 'flex-1'}`}>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-border-1 px-3 py-2">
            <IconButton size="sm" label={t('toolbar.back')} icon={<ArrowLeft size={14} />} disabled={history.at <= 0} onClick={() => setHistory((h) => ({ ...h, at: h.at - 1 }))} />
            <IconButton size="sm" label={t('toolbar.forward')} icon={<ArrowRight size={14} />} disabled={history.at >= history.stack.length - 1} onClick={() => setHistory((h) => ({ ...h, at: h.at + 1 }))} />
            <IconButton size="sm" label={t('toolbar.up')} icon={<ArrowUp size={14} />} disabled={!path || parentOf(path) === null} onClick={() => path && parentOf(path) && go(parentOf(path) ?? '/')} />
            <IconButton size="sm" label={t('toolbar.refresh')} icon={<RefreshCw size={14} />} onClick={() => void listing.refetch()} />
            <div className="min-w-0 flex-1">
              {editingPath !== null ? (
                <form
                  onSubmit={(e) => {
                    e.preventDefault();
                    const next = normalizePath(editingPath);
                    if (!next) {
                      toast({ tone: 'warn', text: t('toolbar.pathInvalid') });
                      return;
                    }
                    setEditingPath(null);
                    go(next);
                  }}
                >
                  <TextInput mono autoFocus aria-label={t('toolbar.path')} value={editingPath} onChange={(e) => setEditingPath(e.target.value)} onBlur={() => setEditingPath(null)} onKeyDown={(e) => e.key === 'Escape' && setEditingPath(null)} className="h-7 text-xs" />
                </form>
              ) : (
                <ol aria-label={t('toolbar.path')} className="num flex min-w-0 items-center gap-0.5 overflow-hidden text-xs" onDoubleClick={() => setEditingPath(path ?? '/')} title={t('toolbar.pathEdit')}>
                  {crumbList.map((c, i) => (
                    <li key={c.path} className="flex min-w-0 items-center gap-0.5">
                      {i > 1 && <span aria-hidden className="text-fg-3">/</span>}
                      <button type="button" data-drop-dir={c.path} onClick={() => go(c.path)} className={`truncate rounded-[4px] px-1.5 py-0.5 hover:bg-hover ${i === crumbList.length - 1 ? 'font-medium text-fg-1' : 'text-fg-2'} ${dropDir === c.path ? 'bg-tint-info' : ''}`} aria-current={i === crumbList.length - 1 ? 'location' : undefined}>
                        {c.label}
                      </button>
                    </li>
                  ))}
                </ol>
              )}
            </div>
            <TextInput leading={<Search size={13} />} aria-label={t('toolbar.filter')} placeholder={t('toolbar.filter')} value={filter} onChange={(e) => setFilter(e.target.value)} className="h-7 w-44 text-xs" />
            <IconButton size="sm" label={t('toolbar.newFolder')} icon={<FolderPlus size={14} />} disabled={!path} onClick={() => setDialog({ kind: 'folder' })} />
            <IconButton
              size="sm"
              label={hasIgnore ? t('ignore.editFile') : t('ignore.newFile')}
              icon={<ListPlus size={14} />}
              disabled={!path || !effectiveAccess}
              onClick={() => {
                if (!path || !effectiveAccess) return;
                if (hasIgnore) openTab({ serverId, access: effectiveAccess, path: ignorePath(path), name: ARKAIGNORE });
                else newIgnore(path);
              }}
            />
            <Button
              size="sm"
              icon={<Upload size={14} />}
              disabled={!path}
              onClick={async () => {
                const picked = await getBackend().pickUploadFiles().catch(() => []);
                if (path) void startUpload(path, picked);
              }}
            >
              {t('toolbar.upload')}
            </Button>
            <Segmented
              size="sm"
              label={t('toolbar.view')}
              value={view}
              onChange={setView}
              options={[
                { value: 'list', label: <List size={13} aria-hidden />, ariaLabel: t('toolbar.list') },
                { value: 'grid', label: <LayoutGrid size={13} aria-hidden />, ariaLabel: t('toolbar.grid') },
              ]}
            />
          </div>
          <div
            className={`relative flex min-h-0 flex-1 flex-col overflow-hidden ${dropDir && dropDir === path ? 'bg-tint-info' : ''}`}
            data-drop-dir={path ?? undefined}
            data-testid="files-drop-zone"
            {...drop.handlers}
            style={{ scrollPaddingBottom: 'var(--dock-h, 0px)' }}
          >
            {listing.isError ? (
              <div role="alert" className="flex flex-col items-center gap-3 p-10 text-center text-sm text-fg-2">
                <p className="font-medium text-fg-1">{t('list.error')}</p>
                <p>{fileErrorText(tt, t, listing.error)}</p>
                <Button size="sm" onClick={() => void listing.refetch()}>
                  {t('list.retry')}
                </Button>
              </div>
            ) : !listing.data ? (
              <p className="p-10 text-center text-sm text-fg-3">{t('window.loading')}</p>
            ) : entries.length === 0 ? (
              <p className="p-10 text-center text-sm text-fg-3">{filter ? t('list.emptyFiltered', { filter }) : t('list.empty')}</p>
            ) : (
              <FileList
                dir={path ?? '/'}
                entries={entries}
                view={view}
                compact={hasTabs || transfersOpen}
                selected={selected}
                focused={focused}
                dropDir={dropDir}
                onSelect={select}
                onFocus={setFocused}
                onOpen={open}
                onQuickLook={(e) => void quickLook(e)}
                onDelete={() => selectedEntries.length > 0 && setDialog({ kind: 'delete', entries: selectedEntries })}
                onRename={(e) => setDialog({ kind: 'rename', entry: e })}
                onUp={() => path && parentOf(path) && go(parentOf(path) ?? '/')}
                menu={menu}
              />
            )}
            {dropDir && (
              <div aria-live="polite" className="pointer-events-none absolute inset-x-0 bottom-3 z-10 mx-auto w-fit rounded-full bg-info px-3 py-1 text-xs font-medium text-accent-fg shadow-float">
                {dropDir === path ? t('list.dropHere', { path: dropDir }) : t('list.dropFolder', { name: nameOf(dropDir) })}
              </div>
            )}
          </div>
          <footer className="num flex shrink-0 items-center gap-3 border-t border-border-1 px-4 py-1.5 text-[11px] text-fg-3">
            <span>{t('list.items', { count: entries.length })}</span>
            {selected.size > 0 && <span>{t('list.selected', { count: selected.size })}</span>}
          </footer>
        </section>
        {hasTabs && <EditorPane />}
        {transfersOpen && <TransfersPanel onClose={() => setTransfersOpen(false)} />}
      </div>

      {dialog?.kind === 'folder' && path && effectiveAccess && (
        <NameDialog
          open
          mode="folder"
          initial=""
          where={path}
          pending={createFolder.isPending}
          onCancel={() => setDialog(null)}
          onSubmit={(name) =>
            createFolder.mutate(
              { serverId, access: effectiveAccess, path, name },
              {
                onSuccess: () => {
                  setDialog(null);
                  toast({ tone: 'ok', text: t('toast.created', { name }) });
                },
                onError: fail,
              },
            )
          }
        />
      )}
      {dialog?.kind === 'rename' && effectiveAccess && (
        <NameDialog
          open
          mode="rename"
          initial={dialog.entry.name}
          where={dialog.entry.name}
          pending={rename.isPending}
          onCancel={() => setDialog(null)}
          onSubmit={(newName) =>
            rename.mutate(
              { serverId, access: effectiveAccess, path: dialog.entry.path, newName },
              {
                onSuccess: () => {
                  setDialog(null);
                  toast({ tone: 'ok', text: t('toast.renamed', { name: newName }) });
                },
                onError: fail,
              },
            )
          }
        />
      )}
      {dialog?.kind === 'delete' && effectiveAccess && (
        <DeleteDialog
          open
          serverId={serverId}
          access={effectiveAccess}
          paths={dialog.entries.map((e) => e.path)}
          names={dialog.entries.map((e) => e.name)}
          onCancel={() => setDialog(null)}
          onOpenVersion={(versionId) => {
            setDialog(null);
            onClose();
            useCatalogUi.getState().setTab('versions');
            useCatalogUi.getState().openReport(versionId);
            navigate('catalog');
          }}
          onConfirm={() => {
            const names = dialog.entries.map((e) => e.name);
            remove.mutate(
              { serverId, access: effectiveAccess, paths: dialog.entries.map((e) => e.path) },
              {
                onSuccess: () => {
                  setDialog(null);
                  setSelected(new Set());
                  toast({ tone: 'neutral', text: t('delete.queued', { name: names.length === 1 ? (names[0] ?? '') : `${names.length}` }) });
                },
                onError: fail,
              },
            );
          }}
        />
      )}
      {dialog?.kind === 'upload' && (
        <UploadDialog open remoteDir={dialog.dir} items={dialog.items} pending={upload.isPending} onCancel={() => setDialog(null)} onSubmit={(items) => submitUpload(dialog.dir, items)} />
      )}
      {dialog?.kind === 'versions' && effectiveAccess && <VersionsDialog serverId={serverId} path={dialog.entry.path} access={effectiveAccess} onClose={() => setDialog(null)} />}
      {dialog?.kind === 'quickLook' && <QuickLook entry={dialog.entry} file={dialog.file} onClose={() => setDialog(null)} onEdit={() => { if (effectiveAccess) openTab({ serverId, access: effectiveAccess, path: dialog.entry.path, name: dialog.entry.name }); setDialog(null); }} />}
    </>
  );
}

function QuickLook({ entry, file, onClose, onEdit }: { entry: FileEntryDto; file: TextFileDto | null; onClose(): void; onEdit(): void }) {
  const { t } = useTranslation('files');
  return (
    <RadixDialog.Root open onOpenChange={(o) => !o && onClose()}>
      <RadixDialog.Portal>
        <RadixDialog.Overlay className="fixed inset-0 z-50 bg-[var(--scrim)]" />
        <RadixDialog.Content className="fixed top-1/2 left-1/2 z-50 flex max-h-[80vh] w-[min(760px,90vw)] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float" aria-describedby={undefined}>
          <header className="flex items-center gap-3 border-b border-border-1 px-4 py-3">
            <RadixDialog.Title className="min-w-0 flex-1 truncate text-sm font-semibold">{t('quickLook.title', { name: entry.name })}</RadixDialog.Title>
            {file?.kind === 'text' && (
              <Button size="sm" variant="primary" onClick={onEdit}>
                {t('quickLook.open')}
              </Button>
            )}
            <IconButton size="sm" label={t('window.close')} icon={<X size={14} />} onClick={onClose} tooltip={false} />
          </header>
          <div className="min-h-0 flex-1 overflow-auto p-4">
            {!file ? (
              <p className="text-sm text-fg-3">{t('editor.loading', { name: entry.name })}</p>
            ) : file.kind === 'text' ? (
              <pre className="font-mono text-xs leading-relaxed whitespace-pre-wrap text-fg-1">{file.content.slice(0, 20_000)}</pre>
            ) : file.kind === 'binary' ? (
              <p className="text-sm text-fg-2">{t('editor.binary', { name: entry.name })}</p>
            ) : (
              <p className="text-sm text-fg-2">{t('editor.tooLarge', { name: entry.name, size: String(file.size), limit: String(file.limit) })}</p>
            )}
          </div>
        </RadixDialog.Content>
      </RadixDialog.Portal>
    </RadixDialog.Root>
  );
}
