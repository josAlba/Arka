/** "Apariencia" of a server: a summary row (avatar, where the colour comes from) that unfolds the editor. */
import { ChevronDown } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { ACCENT_HUE, hueOf } from '@/design-system/identity';
import { IdentityAvatar } from '@/design-system/IdentityAvatar';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { AccessKind, ServerGroupDto } from '@/lib/contracts';
import { defaultIcon, resolveIcon } from '@/shell/identity';
import type { AppearanceDraft } from '../../model/appearance';
import { AppearanceEditor } from './AppearanceEditor';

export function AppearanceSection({
  name,
  value,
  onChange,
  open,
  onToggle,
  inheritedGroup,
  accesses,
}: {
  name: string;
  value: AppearanceDraft;
  onChange: (value: AppearanceDraft) => void;
  open: boolean;
  onToggle: () => void;
  inheritedGroup: ServerGroupDto | null;
  accesses: readonly AccessKind[];
}) {
  const { t } = useTranslation();
  const inherited = inheritedGroup?.identity.color
    ? { hue: inheritedGroup.identity.hue, label: t('appearance.inherit.group', { name: inheritedGroup.name }) }
    : { hue: ACCENT_HUE, label: t('appearance.inherit.accent') };
  const tones = useIdentityTones(value.color ? hueOf(value.color) : inherited.hue);
  const { Icon, src } = resolveIcon(value.icon ?? undefined, defaultIcon('server', accesses));
  const source = value.color
    ? t('appearance.source.own')
    : inheritedGroup?.identity.color
      ? t('appearance.source.group', { name: inheritedGroup.name })
      : t('appearance.source.accent');
  return (
    <section aria-labelledby="server-appearance" className="flex flex-col gap-4 rounded-lg border border-border-1 p-3.5">
      <div className="flex items-center gap-3">
        <IdentityAvatar tones={tones} icon={Icon} imageSrc={src} size={36} />
        <div className="min-w-0 flex-1">
          <h3 id="server-appearance" className="text-sm font-semibold text-fg-1">
            {t('appearance.title')}
          </h3>
          <p className="truncate text-xs text-fg-3">
            {name} · {source}
          </p>
        </div>
        <Button
          size="sm"
          variant="ghost"
          aria-expanded={open}
          aria-controls="server-appearance-editor"
          icon={<ChevronDown size={13} aria-hidden style={{ transform: open ? 'rotate(180deg)' : undefined, transition: 'transform var(--motion-quick) var(--ease-standard)' }} />}
          onClick={onToggle}
        >
          {open ? t('appearance.hide') : t('appearance.customize')}
        </Button>
      </div>
      {open && (
        <div id="server-appearance-editor">
          <AppearanceEditor value={value} onChange={onChange} kind="server" inherited={inherited} accesses={accesses} />
        </div>
      )}
    </section>
  );
}
