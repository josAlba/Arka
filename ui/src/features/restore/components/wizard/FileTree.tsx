/**
 * The contents of a files version as a tree with checkboxes. Each folder is listed when it is
 * opened (`GetVersionContents`, one level per call); the selection is a list of entries
 * (`model/selection`) and toggling reads the listings already loaded.
 */
import { useQueryClient } from '@tanstack/react-query';
import { ChevronRight, File, Folder, FolderOpen, LoaderCircle } from 'lucide-react';
import { motion } from 'motion/react';
import { useCallback, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Checkbox } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionContentsDto, VersionEntryDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { queryKeys, useVersionContents } from '@/lib/ipc';
import { checkState, ROOT, toggleEntry } from '../../model/selection';

const INDENT = 18;

export function FileTree({ versionId, selection, onChange }: { versionId: string; selection: readonly string[]; onChange: (selection: string[]) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const client = useQueryClient();
  const root = useVersionContents(versionId, ROOT);
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set([ROOT]));

  const childrenOf = useCallback(
    (dir: string) => client.getQueryData<VersionContentsDto>(queryKeys.versionContents(versionId, dir))?.entries.map((e) => e.path),
    [client, versionId],
  );
  const toggle = (path: string) => onChange(toggleEntry(selection, path, childrenOf));
  const flip = (path: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  return (
    <div className="overflow-hidden rounded-md border border-border-1 bg-bg-0/40">
      <div className="flex h-9 items-center gap-3 border-b border-border-1 px-3">
        <Checkbox checked={checkState(selection, ROOT)} onChange={() => toggle(ROOT)} label={t('restore.wizard.where.files.all')} />
        <span className="text-xs font-medium text-fg-1">{t('restore.wizard.where.files.all')}</span>
        {root.data && (
          <span className="num ml-auto text-[11px] text-fg-3">
            {t('restore.wizard.where.files.files', { count: root.data.totalFiles, n: formatNumber(root.data.totalFiles, locale) })} · {formatBytes(root.data.totalBytes, locale)}
          </span>
        )}
      </div>
      <div role="tree" aria-label={t('restore.wizard.where.files.contents')} className="max-h-[260px] overflow-y-auto overscroll-contain py-1">
        <Level versionId={versionId} dir={ROOT} depth={0} selection={selection} open={open} onToggle={toggle} onFlip={flip} />
      </div>
    </div>
  );
}

function Level({
  versionId,
  dir,
  depth,
  selection,
  open,
  onToggle,
  onFlip,
}: {
  versionId: string;
  dir: string;
  depth: number;
  selection: readonly string[];
  open: ReadonlySet<string>;
  onToggle: (path: string) => void;
  onFlip: (path: string) => void;
}) {
  const { t } = useTranslation();
  const q = useVersionContents(versionId, dir);
  if (!q.data) {
    return (
      <div className="flex h-8 items-center gap-2 text-xs text-fg-3" style={{ paddingLeft: 12 + depth * INDENT }} aria-busy>
        <LoaderCircle size={12} className="loop-spin" aria-hidden />
        {t('restore.wizard.where.files.loading')}
      </div>
    );
  }
  return (
    <ul role="group">
      {q.data.entries.map((e) => (
        <Entry key={e.path} versionId={versionId} entry={e} depth={depth} selection={selection} open={open} onToggle={onToggle} onFlip={onFlip} />
      ))}
    </ul>
  );
}

function Entry({
  versionId,
  entry: e,
  depth,
  selection,
  open,
  onToggle,
  onFlip,
}: {
  versionId: string;
  entry: VersionEntryDto;
  depth: number;
  selection: readonly string[];
  open: ReadonlySet<string>;
  onToggle: (path: string) => void;
  onFlip: (path: string) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const expanded = e.isDir && open.has(e.path);
  const state = checkState(selection, e.path);
  const Icon = e.isDir ? (expanded ? FolderOpen : Folder) : File;
  return (
    <li role="treeitem" aria-expanded={e.isDir ? expanded : undefined} aria-selected={state === true}>
      <div className={cx('flex h-8 items-center gap-2 pr-3 hover:bg-hover', state === false && 'text-fg-3')} style={{ paddingLeft: 8 + depth * INDENT }}>
        {e.isDir ? (
          <button
            type="button"
            onClick={() => onFlip(e.path)}
            aria-label={expanded ? t('restore.wizard.where.files.collapse', { name: e.name }) : t('restore.wizard.where.files.expand', { name: e.name })}
            className="grid size-5 place-items-center rounded-[5px] text-fg-3 hover:bg-hover hover:text-fg-1"
          >
            <motion.span animate={{ rotate: expanded ? 90 : 0 }} transition={reduced ? reducedPreset : spring.snappy} className="grid place-items-center">
              <ChevronRight size={13} aria-hidden />
            </motion.span>
          </button>
        ) : (
          <span className="w-5" />
        )}
        <Checkbox checked={state} onChange={() => onToggle(e.path)} label={e.path} />
        <Icon size={14} className={cx('shrink-0', e.isDir ? 'text-fg-2' : 'text-fg-3')} aria-hidden />
        <span className={cx('num min-w-0 flex-1 truncate text-[12.5px]', state === false ? 'text-fg-3' : 'text-fg-1')} title={e.path}>
          {e.name}
        </span>
        {e.isDir && <span className="num text-[11px] text-fg-3">{t('restore.wizard.where.files.files', { count: e.files, n: formatNumber(e.files, locale) })}</span>}
        <span className="num w-20 text-right text-[11px] text-fg-2">{formatBytes(e.size, locale)}</span>
      </div>
      {expanded && <Level versionId={versionId} dir={e.path} depth={depth + 1} selection={selection} open={open} onToggle={onToggle} onFlip={onFlip} />}
    </li>
  );
}
