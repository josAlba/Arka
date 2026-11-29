/**
 * The optional folder of the `Local` access (SDD §6.2): typed or chosen with the system dialog.
 * On a removable volume its UUID is kept (`LocateVolume`), like the files sources of tasks.
 */
import { FolderOpen, Usb } from 'lucide-react';
import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, TextInput } from '@/design-system/primitives';
import { useLocateVolume } from '@/lib/ipc-destinations';
import { usePickFolder } from '@/lib/ipc-files';
import type { AccessForm } from '../model/form';

export function LocalFolderField({
  access: a,
  onChange,
  error,
}: {
  access: AccessForm;
  onChange: (patch: Partial<AccessForm>) => void;
  error: string | null;
}) {
  const { t } = useTranslation();
  const pick = usePickFolder();
  const path = a.folder.trim();
  const located = useLocateVolume(path.startsWith('/') ? path : null);
  const volume = located.data;
  // The stored folder keeps its volume while it is unplugged: only a new path is located again.
  const stored = useRef(a.folderVolume ? path : null);
  useEffect(() => {
    if (!path) {
      if (a.folderVolume) onChange({ folderVolume: null });
      return;
    }
    if (!volume || path === stored.current) return;
    const next = volume.removable && volume.volume ? { uuid: volume.volume.uuid, relativeRoot: volume.relativeRoot, label: volume.volume.name } : null;
    const same =
      next?.uuid === a.folderVolume?.uuid && next?.relativeRoot === a.folderVolume?.relativeRoot && next?.label === a.folderVolume?.label;
    if (!same) onChange({ folderVolume: next });
  }, [path, volume, a.folderVolume, onChange]);

  return (
    <div className="flex flex-col gap-2">
      <Field label={t('servers.editor.localFolder.label')} hint={t('servers.editor.localFolder.hint')} error={error}>
        {({ id, describedBy, invalid }) => (
          <div className="flex gap-2">
            <TextInput
              id={id}
              mono
              spellCheck={false}
              autoCapitalize="off"
              className="flex-1"
              placeholder={t('servers.editor.localFolder.placeholder')}
              aria-describedby={describedBy}
              aria-invalid={invalid || undefined}
              value={a.folder}
              onChange={(e) => onChange({ folder: e.target.value })}
            />
            <Button
              size="sm"
              variant="ghost"
              icon={<FolderOpen size={13} aria-hidden />}
              disabled={pick.isPending}
              onClick={() => {
                void pick.mutateAsync().then((chosen) => chosen && onChange({ folder: chosen }));
              }}
            >
              {t('servers.editor.localFolder.pick')}
            </Button>
          </div>
        )}
      </Field>
      {a.folderVolume && path && (
        <p role="note" className="flex items-start gap-2 text-xs text-fg-3" data-testid="local-folder-removable">
          <Usb size={13} aria-hidden className="mt-px shrink-0 text-fg-2" />
          {t('servers.editor.localFolder.removable', { label: a.folderVolume.label })}
        </p>
      )}
    </div>
  );
}
