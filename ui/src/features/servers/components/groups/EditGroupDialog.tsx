/**
 * Name and appearance of a group (one dialog: both are what the group looks like). The
 * appearance is its identity colour — inherited by its servers without one — and its icon.
 */
import { Palette } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { ACCENT_HUE } from '@/design-system/identity';
import { Button, Dialog, Field, TextInput } from '@/design-system/primitives';
import { errorCode, errorText } from '@/lib/errors';
import type { ServerGroupDto } from '@/lib/contracts';
import { useRenameServerGroup, useSetServerGroupAppearance } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { groupDraft, draftToAppearance, sameDraft, type AppearanceDraft } from '../../model/appearance';
import { AppearanceEditor } from '../appearance/AppearanceEditor';

export const GROUP_NAME_MAX = 40;

export function EditGroupDialog({
  group,
  focus,
  open,
  onClose,
}: {
  group: ServerGroupDto;
  focus: 'name' | 'color';
  open: boolean;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const rename = useRenameServerGroup();
  const setAppearance = useSetServerGroupAppearance();
  const [name, setName] = useState(group.name);
  const initial = groupDraft(group);
  const [draft, setDraft] = useState<AppearanceDraft>(initial);
  const [error, setError] = useState<string | null>(null);
  const trimmed = name.trim();
  const invalid = trimmed.length === 0 || trimmed.length > GROUP_NAME_MAX;
  const pending = rename.isPending || setAppearance.isPending;

  const submit = async (e?: FormEvent) => {
    e?.preventDefault();
    if (invalid) return;
    try {
      if (trimmed !== group.name) await rename.mutateAsync({ groupId: group.id, name: trimmed });
      if (!sameDraft(draft, initial)) await setAppearance.mutateAsync({ groupId: group.id, appearance: draftToAppearance(draft) });
      if (trimmed !== group.name) toast({ tone: 'ok', text: t('groups.toast.renamed', { name: trimmed }) });
      else if (!sameDraft(draft, initial)) toast({ tone: 'ok', text: t('appearance.saved', { name: trimmed }) });
      onClose();
    } catch (err) {
      setError(errorCode(err) === 'name_taken' ? t('toast.errors.name_taken') : errorText(t, err));
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('appearance.editOf', { name: group.name })}
      icon={<Palette size={17} />}
      size="lg"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" disabled={invalid || pending} onClick={() => void submit()}>
            {t('groups.rename.save')}
          </Button>
        </>
      }
    >
      <form className="flex flex-col gap-5" onSubmit={(e) => void submit(e)}>
        <Field label={t('groups.rename.label')} error={error ?? (trimmed.length > GROUP_NAME_MAX ? t('groups.manage.tooLong') : null)}>
          {({ id, describedBy, invalid: bad }) => (
            <TextInput
              id={id}
              aria-describedby={describedBy}
              aria-invalid={bad || undefined}
              value={name}
              maxLength={GROUP_NAME_MAX + 10}
              autoFocus={focus === 'name'}
              data-autofocus={focus === 'name' ? true : undefined}
              onChange={(e) => {
                setName(e.target.value);
                setError(null);
              }}
            />
          )}
        </Field>
        <AppearanceEditor value={draft} onChange={setDraft} kind="group" inherited={{ hue: ACCENT_HUE, label: t('appearance.inherit.accent') }} />
        <p className="-mt-2 text-xs text-fg-3">{t('appearance.inherit.groupHint')}</p>
      </form>
    </Dialog>
  );
}
