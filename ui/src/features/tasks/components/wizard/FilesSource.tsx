/**
 * Files source: remote directory explorer (breadcrumb, "use this folder"),
 * include/exclude glob editors and a live preview of what the globs select.
 * Editing a task (`lockRoot`), the folder is fixed and only the selection changes (SDD §6.3.2).
 */
import { ArrowUp, Check, CornerDownLeft, File, FileX2, Folder, FolderCheck, ListPlus, TriangleAlert, Usb, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type KeyboardEvent } from 'react';
import { IgnoreEditorDialog, type IgnoreEditorTarget } from '@/features/files/components/IgnoreEditorDialog';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Button, CountUp, Field, IconButton, Skeleton, Switch, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AccessKind, FileSelectionPreviewDto } from '@/lib/contracts';
import type { FileAccessKind } from '@/lib/contracts-files';
import { ARKAIGNORE } from '@/lib/ignore';
import { errorText } from '@/lib/errors';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useBrowseSource } from '@/lib/ipc';
import { validateGlob } from '@/lib/mock/glob';
import type { DraftAction } from '../../hooks/useWizardDraft';
import type { WizardDraft } from '../../model/draft';
import { isAbsolutePath, normalizeRoot, parentOf } from '../../model/paths';

export function FilesSource({
  serverId,
  access,
  draft,
  dispatch,
  preview,
  startDir,
  lockRoot = false,
}: {
  serverId: string;
  access: AccessKind;
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
  preview: FileSelectionPreviewDto | undefined;
  /** Where the explorer opens without a root (the folder of the `Local` access). */
  startDir?: string | undefined;
  /** An existing task: the folder (its resource) cannot change. */
  lockRoot?: boolean;
}) {
  const { t } = useTranslation();
  const [ignoreTarget, setIgnoreTarget] = useState<IgnoreEditorTarget | null>(null);
  const fileAccess: FileAccessKind | null = access === 'sftp' || access === 'ftp' || access === 'local' ? access : null;
  const editIgnore = (dir: string) => fileAccess && setIgnoreTarget({ serverId, access: fileAccess, dir });
  return (
    <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-5">
      <Explorer
        serverId={serverId}
        access={access}
        root={draft.root}
        {...(lockRoot ? {} : { onUse: (root: string) => dispatch({ type: 'root', root }) })}
        {...(fileAccess ? { onIgnore: editIgnore } : {})}
        {...(startDir ? { startDir } : {})}
      />
      <IgnoreEditorDialog
        target={ignoreTarget}
        onClose={() => setIgnoreTarget(null)}
        {...(isAbsolutePath(draft.root) ? { root: normalizeRoot(draft.root) } : {})}
        removable={draft.volume !== null}
      />
      <div className="flex min-h-0 flex-col gap-4 overflow-y-auto pr-1">
        <Field label={t('tasks.wizard.resource.root')}>
          {({ id, describedBy }) => (
            <TextInput
              id={id}
              aria-describedby={describedBy}
              mono
              readOnly={lockRoot}
              data-testid="files-root"
              value={draft.root}
              placeholder={t('tasks.wizard.resource.rootPlaceholder')}
              onChange={(e) => dispatch({ type: 'root', root: e.target.value })}
            />
          )}
        </Field>
        {draft.volume && <RemovableNote label={draft.volume.label} />}
        <GlobEditor
          label={t('tasks.wizard.resource.include')}
          hint={t('tasks.wizard.resource.includeHint')}
          globs={draft.include}
          onChange={(include) => dispatch({ type: 'globs', include })}
        />
        <GlobEditor
          label={t('tasks.wizard.resource.exclude')}
          hint={t('tasks.wizard.resource.excludeHint')}
          globs={draft.exclude}
          onChange={(exclude) => dispatch({ type: 'globs', exclude })}
        />
        <div className="flex flex-wrap gap-x-6 gap-y-2">
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={draft.followSymlinks} onCheckedChange={(v) => dispatch({ type: 'files', followSymlinks: v })} label={t('tasks.wizard.resource.followSymlinks')} />
            {t('tasks.wizard.resource.followSymlinks')}
          </label>
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={draft.preserveMetadata} onCheckedChange={(v) => dispatch({ type: 'files', preserveMetadata: v })} label={t('tasks.wizard.resource.preserveMetadata')} />
            {t('tasks.wizard.resource.preserveMetadata')}
          </label>
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={draft.respectArkaignore} onCheckedChange={(v) => dispatch({ type: 'files', respectArkaignore: v })} label={t('tasks.wizard.resource.ignore.respectArkaignore')} />
            {t('tasks.wizard.resource.ignore.respectArkaignore')}
          </label>
          <label className="flex items-center gap-2 text-sm text-fg-2">
            <Switch checked={draft.respectGitignore} onCheckedChange={(v) => dispatch({ type: 'files', respectGitignore: v })} label={t('tasks.wizard.resource.ignore.respectGitignore')} />
            {t('tasks.wizard.resource.ignore.respectGitignore')}
          </label>
        </div>
        <Preview root={draft.root} preview={preview} {...(fileAccess ? { onEditIgnore: editIgnore } : {})} />
      </div>
    </div>
  );
}

/** The root is on a removable volume (SDD §6.3.1): Arka keeps its UUID. */
function RemovableNote({ label }: { label: string }) {
  const { t } = useTranslation('destinations');
  return (
    <p role="note" className="-mt-2 flex items-start gap-2 rounded-md border border-border-1 bg-bg-1 px-3 py-2 text-xs text-fg-2" data-testid="removable-source">
      <Usb size={14} aria-hidden className="mt-px shrink-0 text-fg-1" />
      <span>
        <span className="font-medium text-fg-1">{t('source.removable', { label })}</span>
        <span className="block text-fg-3">{t('source.removableHint')}</span>
      </span>
    </p>
  );
}

function Explorer({
  serverId,
  access,
  root,
  onUse,
  onIgnore,
  startDir,
}: {
  serverId: string;
  access: AccessKind;
  root: string;
  startDir?: string;
  /** Absent: the folder is fixed (editing a task). */
  onUse?: (path: string) => void;
  /** Create or edit the `.arkaignore` of a folder (SDD §6.3.2). */
  onIgnore?: (dir: string) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const start = startDir?.trim() ?? '';
  const [cwd, setCwd] = useState(() =>
    isAbsolutePath(root) ? parentOf(normalizeRoot(root)) : isAbsolutePath(start) ? normalizeRoot(start) : '/',
  );
  const listing = useBrowseSource({ serverId, access, path: cwd });
  const entries = listing.data?.kind === 'directory' ? listing.data.entries : [];
  const crumbs = cwd === '/' ? [] : cwd.split('/').filter(Boolean);
  const inUse = normalizeRoot(root).replace(/\/+$/, '') === cwd.replace(/\/+$/, '');
  const hasIgnore = entries.some((e) => !e.isDir && e.name === ARKAIGNORE);

  return (
    <div className="flex min-h-0 flex-col overflow-hidden rounded-lg border border-border-1 bg-bg-2/60">
      <div className="flex items-center gap-2 border-b border-border-1 px-3 py-2">
        <IconButton label={t('tasks.wizard.resource.up')} icon={<ArrowUp size={14} />} size="sm" disabled={cwd === '/'} onClick={() => setCwd(parentOf(cwd))} />
        <nav aria-label={t('tasks.wizard.resource.explorer')} className="num flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden text-xs">
          <button type="button" onClick={() => setCwd('/')} className="rounded px-1 py-0.5 text-fg-2 hover:bg-hover hover:text-fg-1">
            /
          </button>
          {crumbs.map((c, i) => {
            const path = `/${crumbs.slice(0, i + 1).join('/')}`;
            return (
              <span key={path} className="flex min-w-0 items-center gap-0.5">
                {i > 0 && <span className="text-fg-3">/</span>}
                <button
                  type="button"
                  onClick={() => setCwd(path)}
                  className={cx('truncate rounded px-1 py-0.5 hover:bg-hover', i === crumbs.length - 1 ? 'text-fg-1' : 'text-fg-2')}
                >
                  {c}
                </button>
              </span>
            );
          })}
        </nav>
        {onIgnore && (
          <IconButton
            size="sm"
            label={hasIgnore ? t('tasks.wizard.resource.ignore.edit') : t('tasks.wizard.resource.ignore.create')}
            icon={<ListPlus size={14} />}
            disabled={!listing.isSuccess}
            onClick={() => onIgnore(cwd)}
            data-testid="ignore-here"
          />
        )}
        {onUse && (
          <Button
            size="sm"
            variant={inUse ? 'ghost' : 'primary'}
            disabled={cwd === '/' || inUse}
            icon={inUse ? <FolderCheck size={13} aria-hidden /> : <Check size={13} aria-hidden />}
            onClick={() => onUse(cwd)}
          >
            {inUse ? t('tasks.wizard.resource.folderInUse') : t('tasks.wizard.resource.useFolder')}
          </Button>
        )}
      </div>
      <ul className="min-h-0 flex-1 overflow-y-auto overscroll-contain py-1" aria-label={cwd}>
        {listing.isPending && (
          <li className="flex flex-col gap-2 p-3">
            {Array.from({ length: 4 }, (_, i) => (
              <Skeleton key={i} className="h-7" />
            ))}
          </li>
        )}
        {listing.isError && <li className="p-3 text-sm text-err">{t('tasks.wizard.resource.loadError', { message: errorText(t, listing.error) })}</li>}
        {listing.isSuccess && entries.length === 0 && <li className="p-3 text-sm text-fg-3">{t('tasks.wizard.resource.emptyDir')}</li>}
        {entries.map((e) => (
          <li key={e.path}>
            {e.isDir ? (
              <button
                type="button"
                onClick={() => setCwd(e.path)}
                aria-label={t('tasks.wizard.resource.open', { name: e.name })}
                className={cx(
                  'flex h-9 w-full items-center gap-2.5 px-3 text-left hover:bg-hover',
                  root.trim().replace(/\/+$/, '') === e.path && 'bg-tint-ok/40',
                )}
              >
                <Folder size={15} className="shrink-0 text-info" aria-hidden />
                <span className="num min-w-0 flex-1 truncate text-[13px] text-fg-1">{e.name}</span>
                <span className="num text-[11px] text-fg-3">{t('tasks.wizard.resource.folders', { count: e.fileCount ?? 0 })}</span>
                <span className="num w-16 text-right text-xs text-fg-2">{formatBytes(e.sizeBytes, locale)}</span>
              </button>
            ) : e.name === ARKAIGNORE && onIgnore ? (
              <button
                type="button"
                onClick={() => onIgnore(cwd)}
                aria-label={t('tasks.wizard.resource.ignore.edit')}
                className="flex h-8 w-full items-center gap-2.5 px-3 text-left text-fg-2 hover:bg-hover hover:text-fg-1"
              >
                <ListPlus size={14} className="shrink-0 text-accent" aria-hidden />
                <span className="num min-w-0 flex-1 truncate text-[12.5px]">{e.name}</span>
                <span className="num w-16 text-right text-xs">{formatBytes(e.sizeBytes, locale)}</span>
              </button>
            ) : (
              <div className="flex h-8 items-center gap-2.5 px-3 text-fg-3">
                <File size={14} className="shrink-0" aria-hidden />
                <span className="num min-w-0 flex-1 truncate text-[12.5px]">{e.name}</span>
                <span className="num w-16 text-right text-xs">{formatBytes(e.sizeBytes, locale)}</span>
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function GlobEditor({ label, hint, globs, onChange }: { label: string; hint: string; globs: string[]; onChange: (globs: string[]) => void }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const [text, setText] = useState('');
  const issue = text.trim() ? validateGlob(text) : null;
  const add = () => {
    const g = text.trim();
    if (!g || validateGlob(g) !== null) return;
    if (!globs.includes(g)) onChange([...globs, g]);
    setText('');
  };
  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      add();
    } else if (e.key === 'Backspace' && text === '' && globs.length > 0) {
      onChange(globs.slice(0, -1));
    }
  };
  return (
    <Field label={label} hint={hint} error={issue ? t('tasks.wizard.issues.badGlob', { pattern: text.trim() }) : null}>
      {({ id, describedBy, invalid }) => (
        <div
          className={cx(
            'flex min-h-9 flex-wrap items-center gap-1.5 rounded-sm border bg-bg-0/60 px-1.5 py-1 focus-within:border-info focus-within:ring-2 focus-within:ring-info/30',
            invalid ? 'border-err/70' : 'border-border-2',
          )}
        >
          <AnimatePresence initial={false}>
            {globs.map((g) => (
              <motion.span
                key={g}
                layout={!reduced}
                initial={{ opacity: 0, scale: reduced ? 1 : 0.85 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: reduced ? 1 : 0.85 }}
                transition={reduced ? reducedPreset : quick}
                className="num inline-flex h-6 items-center gap-1 rounded-[6px] border border-border-2 bg-raised pr-0.5 pl-2 text-xs text-fg-1"
              >
                {g}
                <button
                  type="button"
                  aria-label={t('tasks.wizard.resource.removeGlob', { glob: g })}
                  onClick={() => onChange(globs.filter((x) => x !== g))}
                  className="grid size-5 place-items-center rounded text-fg-3 hover:bg-hover hover:text-fg-1"
                >
                  <X size={11} aria-hidden />
                </button>
              </motion.span>
            ))}
          </AnimatePresence>
          <input
            id={id}
            aria-describedby={describedBy}
            aria-invalid={invalid || undefined}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={onKey}
            onBlur={add}
            placeholder={globs.length === 0 ? t('tasks.wizard.resource.globPlaceholder') : ''}
            className="num h-6 min-w-[140px] flex-1 bg-transparent px-1 text-xs text-fg-1 outline-none placeholder:font-sans placeholder:text-fg-3"
          />
          {text.trim() && !issue && <CornerDownLeft size={12} className="mr-1 text-fg-3" aria-hidden />}
        </div>
      )}
    </Field>
  );
}

function Preview({
  root,
  preview,
  onEditIgnore,
}: {
  root: string;
  preview: FileSelectionPreviewDto | undefined;
  onEditIgnore?: (dir: string) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  if (!root.trim()) {
    return <p className="rounded-md border border-dashed border-border-2 px-4 py-5 text-center text-sm text-fg-3">{t('tasks.wizard.resource.chooseRoot')}</p>;
  }
  const share = preview && preview.totalBytes > 0 ? preview.bytes / preview.totalBytes : 0;
  return (
    <section className="rounded-md border border-border-1 bg-bg-2 p-4" aria-live="polite">
      <p className="text-xs text-fg-3">{t('tasks.wizard.resource.preview')}</p>
      <p className="mt-1 flex items-baseline gap-2">
        <CountUp value={preview?.files ?? 0} format={(n) => formatNumber(Math.round(n), locale)} className="num text-[28px] font-semibold tracking-[-0.03em] text-fg-1" />
        <span className="text-sm text-fg-2">{t('tasks.wizard.resource.filesUnit', { count: preview?.files ?? 0 })}</span>
        <span className="num ml-auto text-lg font-semibold text-ok">{formatBytes(preview?.bytes ?? 0, locale)}</span>
      </p>
      <p className="mt-0.5 text-xs text-fg-3">
        {t('tasks.wizard.resource.previewOf', { files: formatNumber(preview?.totalFiles ?? 0, locale), size: formatBytes(preview?.totalBytes ?? 0, locale) })}
      </p>
      <div className="mt-3 h-1.5 overflow-hidden rounded-full bg-hover" aria-hidden>
        <div className="motion-css h-full origin-left rounded-full bg-accent transition-transform duration-500" style={{ transform: `scaleX(${share})` }} />
      </div>
      {preview && preview.sample.length > 0 && (
        <>
          <p className="mt-3 text-xs text-fg-3">{t('tasks.wizard.resource.sample')}</p>
          <ul className="mt-1.5 flex flex-col gap-0.5">
            {preview.sample.slice(0, 4).map((s) => (
              <li key={s} className="num truncate text-[11.5px] text-fg-2">
                {s}
              </li>
            ))}
          </ul>
        </>
      )}
      {preview && <IgnoreSummary root={root.trim()} preview={preview} {...(onEditIgnore ? { onEdit: onEditIgnore } : {})} />}
    </section>
  );
}

/** Explanations shown at most (the rest: "y N más"). */
const EXPLAINED = 6;

/**
 * What the ignore files of the source exclude (SDD §6.3.2): the total, the files found (each
 * one editable) and, for the first levels, the rule that excluded each entry, like
 * `git check-ignore -v` (`/var/www/.arkaignore:3 · cache/`).
 */
function IgnoreSummary({ root, preview, onEdit }: { root: string; preview: FileSelectionPreviewDto; onEdit?: (dir: string) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const prefix = `${root.replace(/\/+$/, '')}/`;
  const short = (path: string) => (path.startsWith(prefix) ? path.slice(prefix.length) : path);
  const files = preview.ignoreFiles ?? [];
  const ignored = preview.ignored ?? [];
  const warnings = preview.ignoreWarnings ?? [];
  if (files.length === 0 && warnings.length === 0) return null;
  const dirs = preview.ignoredDirs ?? 0;
  return (
    <div className="mt-4 flex flex-col gap-3 border-t border-border-1 pt-3 text-xs" data-testid="ignore-summary">
      <div>
        <p className="text-fg-3">{t('tasks.wizard.resource.ignore.excluded')}</p>
        <p className="mt-0.5 text-fg-1" data-testid="ignore-excluded">
          {(preview.ignoredFiles ?? 0) > 0 || dirs === 0 ? (
            <span className="num font-medium">
              {t('tasks.wizard.resource.ignore.summary', {
                files: `${formatNumber(preview.ignoredFiles ?? 0, locale)} ${t('tasks.wizard.resource.filesUnit', { count: preview.ignoredFiles ?? 0 })}`,
                size: formatBytes(preview.ignoredBytes ?? 0, locale),
              })}
            </span>
          ) : null}
          {(preview.ignoredFiles ?? 0) > 0 && dirs > 0 && <span className="text-fg-3"> · </span>}
          {dirs > 0 && <span className="text-fg-2">{t('tasks.wizard.resource.ignore.summaryDirs', { count: dirs })}</span>}
        </p>
      </div>
      <div>
        <p className="text-fg-3">{t('tasks.wizard.resource.ignore.files')}</p>
        <ul className="mt-1 flex flex-col gap-0.5">
          {files.map((f) => (
            <li key={f.path} className="flex items-center gap-2">
              <ListPlus size={12} aria-hidden className="shrink-0 text-accent" />
              {onEdit ? (
                <button type="button" onClick={() => onEdit(f.dir)} className="num min-w-0 truncate text-left text-fg-1 underline-offset-2 hover:underline" title={t('tasks.wizard.resource.ignore.edit')}>
                  {f.path}
                </button>
              ) : (
                <span className="num min-w-0 truncate text-fg-1">{f.path}</span>
              )}
              <span className="shrink-0 text-fg-3">{t('tasks.wizard.resource.ignore.rules', { count: f.rules })}</span>
            </li>
          ))}
        </ul>
      </div>
      {ignored.length > 0 && (
        <div>
          <p className="text-fg-3">{t('tasks.wizard.resource.ignore.why')}</p>
          <ul className="mt-1 flex flex-col gap-0.5" data-testid="ignore-why">
            {ignored.slice(0, EXPLAINED).map((e) => (
              <li key={e.path} className="num grid grid-cols-[minmax(0,1fr)_auto] items-baseline gap-2 text-[11.5px]">
                <span className="flex min-w-0 items-center gap-1.5 text-fg-2">
                  {e.isDir ? <Folder size={12} aria-hidden className="shrink-0 text-fg-3" /> : <FileX2 size={12} aria-hidden className="shrink-0 text-fg-3" />}
                  <span className="truncate">{e.isDir ? `${e.path}/` : e.path}</span>
                </span>
                <span className="truncate text-fg-3" title={`${e.file}:${e.line}`}>
                  {short(e.file)}:{e.line} · <span className="text-fg-1">{e.pattern}</span>
                </span>
              </li>
            ))}
          </ul>
          {ignored.length > EXPLAINED && <p className="mt-0.5 text-fg-3">{t('tasks.wizard.resource.ignore.more', { count: ignored.length - EXPLAINED })}</p>}
        </div>
      )}
      {warnings.length > 0 && (
        <div role="note">
          <p className="text-fg-3">{t('tasks.wizard.resource.ignore.warnings')}</p>
          <ul className="mt-1 flex flex-col gap-0.5">
            {warnings.map((w) => (
              <li key={`${w.file}:${w.line ?? 0}:${w.message}`} className="flex items-start gap-1.5 text-fg-1">
                <TriangleAlert size={12} aria-hidden className="mt-px shrink-0 text-warn" />
                <span>{w.message}</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
