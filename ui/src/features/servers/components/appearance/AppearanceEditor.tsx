/**
 * Appearance editor of a server or group (SDD §14.4 "Apariencia"): colour (inherit, the
 * palette of 12 and the wheel for a free hue) with the live preview of its line, and the icon
 * (library with search, or an uploaded image with a square crop). "Quitar" goes back to
 * inheriting. Controlled: the caller saves (`SetServerAppearance` / `SetServerGroupAppearance`).
 */
import { ImageIcon, LayoutGrid, RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IdentityAvatar } from '@/design-system/IdentityAvatar';
import { hueOf } from '@/design-system/identity';
import { Button, Tabs } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { AccessKind } from '@/lib/contracts';
import type { AppearanceDraft } from '../../model/appearance';
import { defaultIcon, resolveIcon, type IdentityKind } from '@/shell/identity';
import { ColorField } from './ColorField';
import { IconPicker } from './IconPicker';
import { ImageUpload } from './ImageUpload';
import { LinePreview } from './LinePreview';

export interface AppearanceEditorProps {
  value: AppearanceDraft;
  onChange: (value: AppearanceDraft) => void;
  kind: IdentityKind;
  /** What "inherit" means: the colour of the group, or the app accent. */
  inherited: { hue: number; label: string };
  accesses?: readonly AccessKind[];
}

export function AppearanceEditor({ value, onChange, kind, inherited, accesses }: AppearanceEditorProps) {
  const { t } = useTranslation();
  const [tab, setTab] = useState<'library' | 'image'>(value.icon?.kind === 'image' ? 'image' : 'library');
  const hue = value.color ? hueOf(value.color) : inherited.hue;
  const tones = useIdentityTones(hue);
  const fallback = defaultIcon(kind, accesses);
  const { Icon, src } = resolveIcon(value.icon ?? undefined, fallback);
  const pristine = value.color === null && value.icon === null;

  return (
    <div className="flex flex-col gap-5" data-appearance-editor="">
      <section aria-label={t('appearance.color')}>
        <ColorField
          value={value.color}
          onChange={(color) => onChange({ ...value, color })}
          inherited={inherited}
          preview={<LinePreview tones={tones} icon={Icon} imageSrc={src} />}
        >
          <IdentityAvatar tones={tones} icon={Icon} imageSrc={src} size={64} />
        </ColorField>
      </section>

      <section aria-label={t('appearance.icon')} className="flex flex-col gap-3 border-t border-border-1 pt-4">
        <div className="flex items-center justify-between gap-3">
          <Tabs
            value={tab}
            onChange={setTab}
            label={t('appearance.icon')}
            idPrefix="appearance-icon"
            items={[
              { value: 'library', label: t('appearance.icons.library'), icon: <LayoutGrid size={14} aria-hidden /> },
              { value: 'image', label: t('appearance.icons.image'), icon: <ImageIcon size={14} aria-hidden /> },
            ]}
          />
          <Button
            size="sm"
            variant="ghost"
            icon={<RotateCcw size={13} aria-hidden />}
            disabled={pristine}
            title={t('appearance.removeHint')}
            onClick={() => onChange({ color: null, icon: null })}
          >
            {t('appearance.remove')}
          </Button>
        </div>
        <div id={`appearance-icon-${tab}`} role="tabpanel" aria-labelledby={`appearance-icon-tab-${tab}`}>
          {tab === 'library' ? (
            <IconPicker
              value={value.icon?.kind === 'library' ? value.icon.key : null}
              onChange={(key) => onChange({ ...value, icon: key ? { kind: 'library', key } : null })}
              tones={tones}
              defaultIcon={fallback}
            />
          ) : (
            <ImageUpload tones={tones} currentSrc={value.icon?.kind === 'image' ? src : undefined} onUploaded={(id) => onChange({ ...value, icon: { kind: 'image', id } })} />
          )}
        </div>
      </section>
    </div>
  );
}
