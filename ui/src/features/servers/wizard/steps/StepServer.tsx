/**
 * Step 1: the server itself (alias, host and, optionally, group and appearance). Editing a saved
 * server, it also shows the settings that apply at once (space watch and speed limit).
 */
import { Monitor } from 'lucide-react';
import { useId, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, TextInput } from '@/design-system/primitives';
import { ServerLimitFields } from '@/features/settings/components/bandwidth/LimitButton';
import { SpaceWatchFields } from '@/features/alerts/space/SpaceWatchFields';
import { useServerGroups } from '@/lib/ipc';
import { AppearanceSection } from '../../components/appearance/AppearanceSection';
import { GroupPicker } from '../../components/groups/GroupPicker';
import type { AppearanceDraft } from '../../model/appearance';
import type { ServerFormErrors } from '../../model/validation';
import type { ServerFields, WizardDraft } from '../model/flow';
import { StepTitle } from '../StepTitle';

export interface StepServerProps {
  draft: WizardDraft;
  errors: ServerFormErrors;
  /** The user tried to go on with this step invalid: every error shows. */
  attempted: boolean;
  onServer: (patch: Partial<ServerFields>) => void;
  onAppearance: (value: AppearanceDraft) => void;
  showAppearance: boolean;
  /** The server is saved: its settings that apply at once. */
  savedId?: string;
}

export function StepServer({ draft, errors, attempted, onServer, onAppearance, showAppearance, savedId }: StepServerProps) {
  const { t } = useTranslation();
  const groups = useServerGroups();
  const groupLabel = useId();
  const [touched, setTouched] = useState<{ name?: boolean; host?: boolean }>({});
  const [appearanceOpen, setAppearanceOpen] = useState(showAppearance);
  const s = draft.server;
  const nameError = (attempted || touched.name) && errors.name ? t(errors.name === 'taken' ? 'servers.editor.errors.nameTaken' : 'servers.editor.errors.nameRequired') : null;
  const hostError = (attempted || touched.host) && errors.host ? t(errors.host === 'invalid' ? 'servers.editor.errors.hostInvalid' : 'servers.editor.errors.hostRequired') : null;
  return (
    <>
      <StepTitle title={savedId ? t('serverWizard.steps.server') : t('serverWizard.server.title')} body={t('serverWizard.server.body')} focus={Boolean(savedId)} />
      <div className="flex max-w-[680px] flex-col gap-5">
        <div className="grid grid-cols-[1fr_1.3fr] gap-4">
          <Field label={t('serverWizard.server.name')} hint={t('serverWizard.server.nameHint')} error={nameError}>
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                // A new server starts typing its alias.
                autoFocus={!savedId}
                spellCheck={false}
                autoComplete="off"
                placeholder={t('servers.editor.namePlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={s.name}
                onChange={(e) => onServer({ name: e.target.value })}
                onBlur={() => setTouched((x) => ({ ...x, name: true }))}
              />
            )}
          </Field>
          <Field
            label={t('serverWizard.server.host')}
            hint={t('serverWizard.server.hostHint')}
            error={hostError}
            aside={
              <Button
                size="sm"
                variant="ghost"
                className="-my-1 h-auto px-1 py-0 text-xs leading-4 text-info"
                icon={<Monitor size={12} aria-hidden />}
                title={t('serverWizard.server.thisComputerHint')}
                onClick={() => onServer({ host: 'localhost' })}
              >
                {t('serverWizard.server.thisComputer')}
              </Button>
            }
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                placeholder={t('servers.editor.hostPlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={s.host}
                onChange={(e) => onServer({ host: e.target.value })}
                onBlur={() => setTouched((x) => ({ ...x, host: true }))}
              />
            )}
          </Field>
        </div>

        {(groups.data?.length ?? 0) > 0 && (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-baseline justify-between gap-2">
              <span id={groupLabel} className="text-xs font-medium text-fg-2">
                {t('groups.editor.label')}
              </span>
              <span className="text-xs text-fg-3">{t('serverWizard.server.optional')}</span>
            </div>
            <GroupPicker groups={groups.data ?? []} value={s.groupId} onChange={(groupId) => onServer({ groupId })} labelledBy={groupLabel} />
          </div>
        )}

        <AppearanceSection
          name={s.name.trim() || t('servers.editor.namePlaceholder')}
          value={draft.appearance}
          onChange={onAppearance}
          open={appearanceOpen}
          onToggle={() => setAppearanceOpen((o) => !o)}
          inheritedGroup={groups.data?.find((g) => g.id === s.groupId) ?? null}
          accesses={draft.saved.map((a) => a.kind)}
        />

        {savedId && (
          <section aria-label={t('serverWizard.server.settings')} className="flex flex-col gap-4">
            <SpaceWatchFields serverId={savedId} />
            <ServerLimitFields serverId={savedId} name={s.name} />
          </section>
        )}
      </div>
    </>
  );
}
