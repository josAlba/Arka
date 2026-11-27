/** A setting the backend does not support yet: a "Próximamente" badge with its tooltip. */
import { useTranslation } from 'react-i18next';
import { Badge, Tooltip } from '@/design-system/primitives';

export function ComingSoon() {
  const { t } = useTranslation();
  return (
    <Tooltip content={t('common.comingSoonHint')}>
      <span tabIndex={0} className="inline-flex rounded-full outline-none focus-visible:ring-2 focus-visible:ring-info/40">
        <Badge className="h-5 px-2 text-[11px]">{t('common.comingSoon')}</Badge>
      </span>
    </Tooltip>
  );
}
