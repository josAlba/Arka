/**
 * Files source: remote directory explorer (breadcrumb, "use this folder"),
 * include/exclude glob editors and a live preview of what the globs select.
 */
import { ArrowUp, Check, CornerDownLeft, File, Folder, FolderCheck, Usb, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Button, CountUp, Field, IconButton, Skeleton, Switch, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AccessKind, FileSelectionPreviewDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useBrowseSource } from '@/lib/ipc';
import { validateGlob } from '@/lib/mock/glob';
import type { DraftAction } from '../../hooks/useWizardDraft';
import type { WizardDraft } from '../../model/draft';

export function FilesSource({
  serverId,
  access,
  draft,
  dispatch,
  preview,
}: {
  serverId: string;
  access: AccessKind;
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
  preview: FileSelectionPreviewDto | undefined;
}) {
  const { t } = useTranslation();
  return (
    <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-5">
      <Explorer serverId={serverId} access={access} root={draft.root} onUse={(root) => dispatch({ type: 'root', root })} />
      <div className="flex min-h-0 flex-col gap-4 overflow-y-auto pr-1">
        <Field label={t('tasks.wizard.resource.root')}>
          {({ id, describedBy }) => (
            <TextInput
              id={id}
              aria-describedby={describedBy}
              mono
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
        </div>
        <Preview root={draft.root} preview={preview} />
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

function parentOf(path: string): string {
  const p = path.replace(/\/+$/, '');
  const i = p.lastIndexOf('/');
  return i <= 0 ? '/' : p.slice(0, i);
}

function Explorer({ serverId, access, root, onUse }: { serverId: string; access: AccessKind; root: string; onUse: (path: string) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [cwd, setCwd] = useState(() => (root.trim().startsWith('/') ? parentOf(root.trim()) : '/'));
  const listing = useBrowseSource({ serverId, access, path: cwd });
  const entries = listing.data?.kind === 'directory' ? listing.data.entries : [];
  const crumbs = cwd === '/' ? [] : cwd.split('/').filter(Boolean);
  const inUse = root.trim().replace(/\/+$/, '') === cwd;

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
        <Button
          size="sm"
          variant={inUse ? 'ghost' : 'primary'}
          disabled={cwd === '/' || inUse}
          icon={inUse ? <FolderCheck size={13} aria-hidden /> : <Check size={13} aria-hidden />}
          onClick={() => onUse(cwd)}
        >
          {inUse ? t('tasks.wizard.resource.folderInUse') : t('tasks.wizard.resource.useFolder')}
        </Button>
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
    <Field label={label} hint={hint} error={issue ? t('tasks.wizard.issues.badGlob') : null}>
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

function Preview({ root, preview }: { root: string; preview: FileSelectionPreviewDto | undefined }) {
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
    </section>
  );
}
