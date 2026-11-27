/** Ajustes → Espacio libre: the global thresholds of the space watch (SDD §10.9). */
import { RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { Row, Section } from '@/features/settings/components/Section';
import type { useSaveSettings } from '@/features/settings/hooks/useSaveSettings';
import type { SettingsDto } from '@/lib/contracts';
import { DEFAULT_SPACE_POLICY, type LowSpacePolicyDto } from '@/lib/contracts-alerts';
import { policyValid } from '@/lib/space';
import { PolicyFields } from './PolicyFields';

export function SpaceSettingsSection({ settings, saver }: { settings: SettingsDto; saver: ReturnType<typeof useSaveSettings> }) {
  const { t } = useTranslation('alerts');
  const { t: tApp } = useTranslation();
  const stored = settings.space;
  const [draft, setDraft] = useState<LowSpacePolicyDto>(stored ?? DEFAULT_SPACE_POLICY);
  // A change saved elsewhere (or the first load) replaces the draft.
  const [base, setBase] = useState(stored);
  if (stored !== base) {
    setBase(stored);
    if (stored) setDraft(stored);
  }
  if (!stored) return null;
  const change = (next: LowSpacePolicyDto) => {
    setDraft(next);
    if (policyValid(next)) saver.saveLater('space', { space: next });
  };
  return (
    <Section id="space" title={tApp('settings.sections.space')}>
      <Row label={t('settings.title')} hint={t('settings.description')} stacked>
        <div className="mt-3 flex flex-col gap-3" data-testid="space-settings">
          <PolicyFields idPrefix="space-global" value={draft} onChange={change} />
          <p className="text-xs leading-relaxed text-fg-3">{t('settings.hint')}</p>
          <div>
            <Button size="sm" variant="ghost" icon={<RotateCcw size={13} aria-hidden />} onClick={() => change(DEFAULT_SPACE_POLICY)}>
              {t('settings.reset')}
            </Button>
          </div>
        </div>
      </Row>
    </Section>
  );
}
