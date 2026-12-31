/**
 * The dialogs of the explorer: a name (new folder, rename), the deletion (always confirmed,
 * with what it removes and the backups that include it) and the conflicts of an upload
 * ("Sobrescribir", "Saltar" o "Conservar ambos", with "Aplicar a todos").
 */
import { FolderPlus, PencilLine, ShieldCheck, Trash2, Upload } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, ConfirmDialog, Dialog, Field, Segmented, TextInput } from '@/design-system/primitives';
import type { ConflictChoice, FileAccessKind, UploadItemDto } from '@/lib/contracts-files';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useDeletePreview } from '@/lib/ipc-files';
import { applyToAll, initialConflicts, uploadItems, type ConflictState } from '../model/conflicts';
import { nameProblem } from '../model/paths';

export function NameDialog({
  open,
  mode,
  initial,
  where,
  pending,
  onCancel,
  onSubmit,
}: {
  open: boolean;
  mode: 'folder' | 'rename';
  initial: string;
  /** The folder (new folder) or the current name (rename). */
  where: string;
  pending: boolean;
  onCancel(): void;
  onSubmit(name: string): void;
}) {
  const { t } = useTranslation('files');
  const [name, setName] = useState(initial);
  const [touched, setTouched] = useState(false);
  const problem = nameProblem(name);
  const submit = () => {
    setTouched(true);
    if (!problem && name !== initial) onSubmit(name);
    else if (!problem && mode === 'rename') onCancel();
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onCancel()}
      size="sm"
      icon={mode === 'folder' ? <FolderPlus size={18} /> : <PencilLine size={18} />}
      title={mode === 'folder' ? t('folder.title', { path: where }) : t('rename.title', { name: where })}
      footer={
        <>
          <Button variant="ghost" onClick={onCancel}>
            {mode === 'folder' ? t('folder.cancel') : t('rename.cancel')}
          </Button>
          <Button variant="primary" disabled={pending || (touched && problem !== null)} onClick={submit}>
            {mode === 'folder' ? t('folder.create') : t('rename.submit')}
          </Button>
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <Field label={mode === 'folder' ? t('folder.name') : t('rename.name')} error={touched && problem ? t(`name.${problem}`) : null}>
          {({ id, describedBy, invalid }) => (
            <TextInput
              id={id}
              autoFocus
              aria-describedby={describedBy}
              aria-invalid={invalid}
              value={name}
              onFocus={(e) => {
                // Select the name without its extension, as the Finder does.
                const dot = e.currentTarget.value.lastIndexOf('.');
                e.currentTarget.setSelectionRange(0, dot > 0 ? dot : e.currentTarget.value.length);
              }}
              onChange={(e) => {
                setName(e.target.value);
                setTouched(true);
              }}
            />
          )}
        </Field>
      </form>
    </Dialog>
  );
}

export function DeleteDialog({
  open,
  serverId,
  access,
  paths,
  names,
  onCancel,
  onConfirm,
  onOpenVersion,
}: {
  open: boolean;
  serverId: string;
  access: FileAccessKind;
  paths: string[];
  names: string[];
  onCancel(): void;
  onConfirm(): void;
  onOpenVersion(versionId: string): void;
}) {
  const { t } = useTranslation('files');
  const locale = useLocale();
  const now = useNow();
  const preview = useDeletePreview(open ? { serverId, access, paths } : null);
  const p = preview.data;
  const title = names.length === 1 ? t('delete.title', { count: 1, name: names[0] ?? '' }) : t('delete.title', { count: names.length });
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={(o) => !o && onCancel()}
      icon={<Trash2 size={18} />}
      title={title}
      confirmLabel={t('delete.confirm')}
      pending={!p}
      onConfirm={onConfirm}
    >
      <div className="flex flex-col gap-3" data-testid="delete-preview">
        {p ? (
          <p className="num text-fg-1">
            {p.truncated
              ? t('delete.truncated', { count: p.files + p.dirs })
              : t('delete.summary', {
                  files: t('delete.files', { count: p.files }),
                  dirs: t('delete.dirs', { count: p.dirs }),
                  size: formatBytes(p.bytes, locale),
                })}
          </p>
        ) : (
          <p className="text-fg-3">{t('delete.counting')}</p>
        )}
        <p>{t('delete.irreversible')}</p>
        {p &&
          (p.covered.length === 0 ? (
            <p className="text-fg-3">{t('delete.notCovered')}</p>
          ) : (
            p.covered.map((c) => (
              <div key={c.planId} className="flex items-start gap-2 rounded-sm bg-tint-info px-3 py-2 text-fg-1">
                <ShieldCheck size={15} aria-hidden className="mt-0.5 shrink-0 text-info" />
                <span className="flex-1">
                  {c.versionAt ? t('delete.covered', { when: formatRelative(c.versionAt, now, locale), task: c.planName }) : t('delete.coveredNone', { task: c.planName })}
                </span>
                {c.versionId && (
                  <button type="button" className="shrink-0 text-xs font-medium text-info hover:underline" onClick={() => onOpenVersion(c.versionId ?? '')}>
                    {t('delete.openVersion')}
                  </button>
                )}
              </div>
            ))
          ))}
      </div>
    </ConfirmDialog>
  );
}

export function UploadDialog({
  open,
  remoteDir,
  items,
  pending,
  onCancel,
  onSubmit,
}: {
  open: boolean;
  remoteDir: string;
  items: UploadItemDto[];
  pending: boolean;
  onCancel(): void;
  onSubmit(items: { localPath: string; conflict: ConflictChoice }[]): void;
}) {
  const { t } = useTranslation('files');
  const locale = useLocale();
  const [state, setState] = useState<ConflictState>(() => initialConflicts(items));
  const taken = items.filter((i) => i.exists);
  const options = (['overwrite', 'skip', 'keepBoth'] as const).map((value) => ({ value, label: t(`upload.choice.${value}`) }));
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onCancel()}
      size="md"
      icon={<Upload size={18} />}
      title={t('upload.title', { path: remoteDir })}
      description={t('upload.conflicts', { count: taken.length })}
      footer={
        <>
          <Button variant="ghost" onClick={onCancel}>
            {t('upload.cancel')}
          </Button>
          <Button variant="primary" disabled={pending} onClick={() => onSubmit(uploadItems(items, state))}>
            {t('upload.submit')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3" data-testid="upload-conflicts">
        <div className="flex items-center gap-2 text-xs text-fg-2">
          <span>{t('upload.applyAll')}</span>
          {options.map((o) => (
            <Button key={o.value} size="sm" variant="ghost" onClick={() => setState(applyToAll(state, o.value))}>
              {o.label}
            </Button>
          ))}
        </div>
        <ul className="flex flex-col gap-2">
          {taken.map((item) => (
            <li key={item.localPath} className="flex items-center gap-3 rounded-sm border border-border-1 px-3 py-2">
              <div className="min-w-0 flex-1">
                <p className="truncate text-sm font-medium">{item.name}</p>
                <p className="tnum text-xs text-fg-3">
                  {t('upload.exists')} · {t('upload.item', { size: formatBytes(item.size, locale), files: t('delete.files', { count: item.files }) })}
                </p>
              </div>
              <Segmented
                size="sm"
                label={item.name}
                value={state.choices[item.localPath] ?? 'keepBoth'}
                onChange={(v) => setState({ choices: { ...state.choices, [item.localPath]: v } })}
                options={options}
              />
            </li>
          ))}
        </ul>
      </div>
    </Dialog>
  );
}
