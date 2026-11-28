/** "Explorar datos" (SDD §14.13): opens the dialog before exploring a version, or says why not. */
import { Telescope } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Tooltip } from '@/design-system/primitives';
import { exploreVersion, type ExploreBlock } from '../entry';

export function ExploreButton({
  versionId,
  block,
  onOpen,
  variant = 'secondary',
}: {
  versionId: string;
  block: ExploreBlock | null;
  /** Before opening (e.g. close the dialog that holds the button). */
  onOpen?: () => void;
  variant?: 'secondary' | 'ghost';
}) {
  const { t } = useTranslation();
  const button = (
    <Button
      size="sm"
      variant={variant}
      icon={<Telescope size={13} aria-hidden />}
      disabled={block !== null}
      onClick={() => {
        onOpen?.();
        exploreVersion(versionId);
      }}
    >
      {t('explorer.entry.open')}
    </Button>
  );
  if (!block) return button;
  return (
    <Tooltip content={t(`explorer.entry.disabled.${block}`)}>
      <span tabIndex={0}>{button}</span>
    </Tooltip>
  );
}
