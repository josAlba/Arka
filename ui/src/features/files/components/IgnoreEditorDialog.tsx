/**
 * Create or edit the `.arkaignore` of a folder (SDD §6.3.2), from the task wizard (any folder
 * of its remote browser) and the file explorer. The text starts from what is on the server
 * (or empty) and the templates add up (each one adds only its missing rules); the rules are
 * checked live and the save is atomic with the conflict check of the editor: a file someone
 * created or changed meanwhile is never overwritten without asking.
 */
import { Check, FileX2, ListPlus } from 'lucide-react';
import { lazy, Suspense, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, Dialog } from '@/design-system/primitives';
import type { FileAccessKind, FileStampDto } from '@/lib/contracts-files';
import { addTemplate, IGNORE_TEMPLATE_KEYS, templatesIn } from '@/lib/ignore';
import { useIgnoreFile, useWriteIgnoreFile } from '@/lib/ipc-files';
import { useToasts } from '@/shell/toasts';
import { fileErrorText } from '../model/errors';
import { IgnoreChecks } from './IgnoreChecks';

const TextEditor = lazy(() => import('./TextEditor'));

export interface IgnoreEditorTarget {
  serverId: string;
  access: FileAccessKind;
  /** The folder of the `.arkaignore` (absolute). */
  dir: string;
}

export interface IgnoreEditorDialogProps {
  target: IgnoreEditorTarget | null;
  onClose(): void;
  /** The root of the task (wizard): warns when the folder is outside it. */
  root?: string;
  /** The root is on a removable volume (SDD §6.3.1). */
  removable?: boolean;
  /** After a save (the wizard recomputes its preview; the explorer opens the file). */
  onSaved?(path: string): void;
}

export function IgnoreEditorDialog({ target, onClose, root, removable, onSaved }: IgnoreEditorDialogProps) {
  const { t } = useTranslation('files');
  return (
    <Dialog
      open={target !== null}
      onOpenChange={(o) => !o && onClose()}
      size="lg"
      modalLock
      icon={<ListPlus size={16} aria-hidden />}
      title={target ? t('ignore.title', { dir: target.dir }) : ''}
      description={target ? t('ignore.intro', { dir: target.dir }) : undefined}
    >
      {target && <Body key={`${target.serverId}:${target.access}:${target.dir}`} target={target} root={root} removable={removable} onClose={onClose} onSaved={onSaved} />}
    </Dialog>
  );
}

function Body({
  target,
  root,
  removable,
  onClose,
  onSaved,
}: {
  target: IgnoreEditorTarget;
  root: string | undefined;
  removable: boolean | undefined;
  onClose(): void;
  onSaved: ((path: string) => void) | undefined;
}) {
  const { t } = useTranslation('files');
  const { t: tt } = useTranslation();
  const file = useIgnoreFile(target);
  if (file.isError) {
    return <p className="py-6 text-center text-sm text-err">{fileErrorText(tt, t, file.error)}</p>;
  }
  const f = file.data;
  if (!f || file.isFetching) return <p className="py-6 text-center text-sm text-fg-3">{t('ignore.loading')}</p>;
  if (f.exists && !('content' in f)) {
    return (
      <p className="flex items-center justify-center gap-2 py-6 text-sm text-fg-2">
        <FileX2 size={16} aria-hidden className="text-warn" />
        {t('ignore.unreadable')}
      </p>
    );
  }
  // One editor per read of the server ("Recargar" reads it again).
  return (
    <Editor
      key={file.dataUpdatedAt}
      target={target}
      initial={f.exists ? f.content : ''}
      stamp={f.exists ? f.stamp : undefined}
      root={root}
      removable={removable}
      onReload={() => void file.refetch()}
      onClose={onClose}
      onSaved={onSaved}
    />
  );
}

function Editor({
  target,
  initial,
  stamp,
  root,
  removable,
  onReload,
  onClose,
  onSaved,
}: {
  target: IgnoreEditorTarget;
  initial: string;
  /** The stamp of the file on the server (absent: a new one). */
  stamp: FileStampDto | undefined;
  root: string | undefined;
  removable: boolean | undefined;
  onReload(): void;
  onClose(): void;
  onSaved: ((path: string) => void) | undefined;
}) {
  const { t } = useTranslation('files');
  const { t: tt } = useTranslation();
  const toast = useToasts((s) => s.push);
  const write = useWriteIgnoreFile();
  const [text, setText] = useState(initial);
  const [docKey, setDocKey] = useState(0);
  const [conflict, setConflict] = useState<'changed' | 'created' | null>(null);
  const exists = stamp !== undefined;
  const applied = templatesIn(text);

  const save = (force: boolean) => {
    if (write.isPending) return;
    write.mutate(
      { ...target, content: text, force, ...(stamp && !force ? { expected: stamp } : {}) },
      {
        onSuccess: (outcome) => {
          if (outcome.outcome === 'conflict') {
            setConflict(exists ? 'changed' : 'created');
            return;
          }
          toast({ tone: 'ok', text: exists ? t('ignore.saved') : t('ignore.created', { dir: target.dir }) });
          onSaved?.(`${target.dir.replace(/\/+$/, '')}/.arkaignore`);
          onClose();
        },
        onError: (e) => toast({ tone: 'err', text: t('toast.failed', { message: fileErrorText(tt, t, e) }) }),
      },
    );
  };

  return (
    <div className="flex flex-col gap-3" data-testid="ignore-editor">
      <div className="flex flex-col gap-1.5">
        <p className="text-xs font-medium text-fg-2">
          {t('ignore.templates')} <span className="font-normal text-fg-3">· {t('ignore.templatesHint')}</span>
        </p>
        <div className="flex flex-wrap gap-1.5" role="group" aria-label={t('ignore.templates')}>
          {IGNORE_TEMPLATE_KEYS.map((key) => {
            const done = applied.includes(key);
            return (
              <button
                key={key}
                type="button"
                disabled={done}
                aria-pressed={done}
                title={done ? t('ignore.added') : undefined}
                onClick={() => {
                  setText((current) => addTemplate(current, key, t(`ignore.template.${key}`)));
                  setDocKey((k) => k + 1);
                }}
                className={cx(
                  'motion-css inline-flex h-7 items-center gap-1 rounded-full border px-3 text-xs transition-colors duration-150',
                  done ? 'border-transparent bg-tint-ok text-fg-1' : 'border-border-2 bg-bg-1 text-fg-2 hover:bg-hover hover:text-fg-1',
                )}
              >
                {done && <Check size={12} aria-hidden className="text-ok" />}
                {t(`ignore.template.${key}`)}
              </button>
            );
          })}
        </div>
      </div>
      <div className="h-[260px] overflow-hidden rounded-md border border-border-1 bg-bg-0">
        <Suspense fallback={<p className="p-4 text-sm text-fg-3">{t('ignore.loading')}</p>}>
          <TextEditor initial={text} docKey={`ignore#${docKey}`} language="arkaignore" label={t('ignore.editorLabel')} onChange={setText} onSave={() => save(false)} />
        </Suspense>
      </div>
      <p className="text-[11px] leading-relaxed text-fg-3">{t('ignore.help')}</p>
      <IgnoreChecks text={text} dir={target.dir} {...(root ? { root } : {})} />
      {removable && <p className="text-xs text-fg-3">{t('ignore.removable')}</p>}
      {conflict && (
        <div role="alert" className="flex flex-wrap items-center gap-2 rounded-md bg-tint-err px-3 py-2 text-xs text-fg-1" data-testid="ignore-conflict">
          <span className="flex-1">{conflict === 'changed' ? t('ignore.conflict') : t('ignore.conflictCreated')}</span>
          <Button size="sm" variant="danger" onClick={() => save(true)}>
            {t('ignore.overwrite')}
          </Button>
          <Button size="sm" variant="secondary" onClick={onReload}>
            {t('ignore.reload')}
          </Button>
        </div>
      )}
      <div className="flex justify-end gap-2 border-t border-border-1 pt-3">
        <Button variant="ghost" onClick={onClose}>
          {t('ignore.cancel')}
        </Button>
        <Button variant="primary" disabled={write.isPending} onClick={() => save(false)} data-testid="ignore-save">
          {write.isPending ? t('ignore.saving') : exists ? t('ignore.save') : t('ignore.create')}
        </Button>
      </div>
    </div>
  );
}
