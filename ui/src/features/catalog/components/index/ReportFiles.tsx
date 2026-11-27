/**
 * "Ficheros" of a version: the index as a lazy tree (one `ListVersionFiles` per opened folder)
 * with size, permissions, owner, dates, status and fingerprint of every entry.
 */
import { ChevronRight, File, Folder, FolderOpen, Info, Link2, LoaderCircle } from 'lucide-react';
import { motion } from 'motion/react';
import { Fragment, useState, type CSSProperties } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { IndexEntryDto, VersionReportDto } from '@/lib/contracts';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useVersionFiles } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { octal, permString, toggleFolder } from '../../model/index-format';
import { EmptyNote, FileStatusBadge, HashChip } from './bits';

const GRID = 'grid grid-cols-[minmax(220px,1fr)_80px_84px_132px_116px_116px_118px_96px] items-center gap-x-3';
const INDENT = 18;

export function ReportFiles({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  if (report.summary.kind !== 'files') return <EmptyNote icon={<Folder size={16} aria-hidden />} body={t('catalog.index.files.empty')} />;
  const tree = report.tree;
  const access = (report.server?.accessKind ?? '').toUpperCase() || 'SFTP';
  return (
    <section aria-label={t('catalog.index.files.label')} className="flex min-h-0 flex-1 flex-col gap-3">
      {tree && !tree.hasBtime && (
        <p className="flex items-center gap-2 text-xs text-fg-3" data-testid="no-dates-hint">
          <Info size={13} aria-hidden className="shrink-0 text-info" />
          {t('catalog.index.files.noDates', { access })}
        </p>
      )}
      <div role="treegrid" aria-label={t('catalog.index.files.label')} className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-md border border-border-1">
        <div role="row" className={cx(GRID, 'h-9 shrink-0 border-b border-border-1 bg-bg-2 px-3 text-[11px] font-medium text-fg-3')}>
          <span role="columnheader">{t('catalog.index.files.name')}</span>
          <span role="columnheader" className="text-right">
            {t('catalog.index.files.size')}
          </span>
          <span role="columnheader">{t('catalog.index.files.mode')}</span>
          <span role="columnheader">{t('catalog.index.files.owner')}</span>
          <span role="columnheader">{t('catalog.index.files.modified')}</span>
          <span role="columnheader">{t('catalog.index.files.created')}</span>
          <span role="columnheader">{t('catalog.index.files.status')}</span>
          <span role="columnheader">{t('catalog.index.files.sha')}</span>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain" data-testid="files-tree">
          <FolderRows
            versionId={report.summary.versionId}
            dir=""
            depth={0}
            expanded={expanded}
            onToggle={(path) => setExpanded((cur) => toggleFolder(cur, path))}
          />
        </div>
      </div>
    </section>
  );
}

interface FolderProps {
  versionId: string;
  dir: string;
  depth: number;
  expanded: ReadonlySet<string>;
  onToggle: (path: string) => void;
}

function FolderRows({ versionId, dir, depth, expanded, onToggle }: FolderProps) {
  const { t } = useTranslation();
  const q = useVersionFiles(versionId, dir);
  const pad: CSSProperties = { paddingLeft: 12 + depth * INDENT };
  if (q.isError && !q.data) {
    return (
      <div style={pad} className="py-2 pr-3">
        <LoadError error={q.error} onRetry={() => void q.refetch()} />
      </div>
    );
  }
  if (!q.data) {
    const name = dir.slice(dir.lastIndexOf('/') + 1) || '/';
    return (
      <p role="row" style={pad} className="flex h-9 items-center gap-2 text-xs text-fg-3" aria-busy>
        <LoaderCircle size={12} className="loop-spin" aria-hidden />
        {t('catalog.index.files.loading', { name })}
      </p>
    );
  }
  return (
    <>
      {q.data.entries.map((entry) => (
        <Fragment key={entry.path}>
          <EntryRow entry={entry} depth={depth} open={expanded.has(entry.path)} onToggle={() => onToggle(entry.path)} />
          {entry.isDir && expanded.has(entry.path) && <FolderRows versionId={versionId} dir={entry.path} depth={depth + 1} expanded={expanded} onToggle={onToggle} />}
        </Fragment>
      ))}
    </>
  );
}

function EntryRow({ entry, depth, open, onToggle }: { entry: IndexEntryDto; depth: number; open: boolean; onToggle: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const f = entry.file;
  const link = f?.kind === 'symlink';
  const Icon = entry.isDir ? (open ? FolderOpen : Folder) : link ? Link2 : File;
  const owner = f?.owner || f?.group ? `${f.owner ?? f.uid ?? '?'}:${f.group ?? f.gid ?? '?'}` : '—';
  const date = (iso: string | undefined) =>
    iso ? (
      <span className="num truncate text-[11px] text-fg-2">{formatDateTime(iso, locale)}</span>
    ) : (
      <Tooltip content={t('catalog.index.files.noDate')}>
        <span tabIndex={0} className="num w-fit text-[11px] text-fg-3">
          —
        </span>
      </Tooltip>
    );
  return (
    <motion.div
      role="row"
      aria-level={depth + 1}
      aria-expanded={entry.isDir ? open : undefined}
      data-entry={entry.path}
      className={cx(GRID, 'min-h-9 border-b border-border-1/60 pr-3 transition-colors duration-150 last:border-b-0 hover:bg-hover')}
      initial={{ opacity: 0, y: reduced ? 0 : -3 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : quick}
    >
      <span role="gridcell" className="flex min-w-0 items-center gap-1.5" style={{ paddingLeft: 6 + depth * INDENT }}>
        {entry.isDir ? (
          <button
            type="button"
            onClick={onToggle}
            aria-label={open ? t('catalog.index.files.close', { name: entry.name }) : t('catalog.index.files.open', { name: entry.name })}
            className="grid size-6 shrink-0 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1"
          >
            <ChevronRight size={13} aria-hidden className={cx('transition-transform duration-150', open && 'rotate-90')} />
          </button>
        ) : (
          <span className="size-6 shrink-0" aria-hidden />
        )}
        <Icon size={14} aria-hidden className={cx('shrink-0', entry.isDir ? 'text-info' : 'text-fg-3')} />
        <span className={cx('truncate text-xs', entry.isDir ? 'font-medium text-fg-1' : 'text-fg-1')} title={entry.path}>
          {entry.name}
        </span>
        {link && f.symlinkTarget && (
          <span className="num truncate text-[11px] text-fg-3" title={t('catalog.index.files.link', { target: f.symlinkTarget })}>
            → {f.symlinkTarget}
          </span>
        )}
        {entry.isDir && <span className="ml-1 shrink-0 text-[11px] text-fg-3">{t('catalog.index.files.items', { count: entry.files })}</span>}
      </span>
      <span role="gridcell" className="num text-right text-[11px] text-fg-2">
        {formatBytes(entry.size, locale)}
      </span>
      <span role="gridcell" className="num text-[11px] text-fg-2" title={octal(f?.mode)}>
        {permString(f?.mode)}
      </span>
      <span role="gridcell" className="num truncate text-[11px] text-fg-2" title={owner}>
        {owner}
      </span>
      <span role="gridcell" className="flex min-w-0">
        {date(f?.mtime)}
      </span>
      <span role="gridcell" className="flex min-w-0">
        {date(f?.btime)}
      </span>
      <span role="gridcell" className="flex min-w-0">
        {f && <FileStatusBadge status={f.status} note={f.note} compact />}
      </span>
      <span role="gridcell">{!entry.isDir && <HashChip sha={f?.sha256} label={t('catalog.index.files.copySha', { name: entry.name })} />}</span>
    </motion.div>
  );
}
