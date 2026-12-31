/** The text of the notice: the same in the top bar and in the quick panel. */
import { useTranslation } from 'react-i18next';
import { formatPercent } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { UpdateNotice } from './model';

export function useNoticeText(): (n: UpdateNotice) => string {
  const { t } = useTranslation('updates');
  const locale = useLocale();
  return (n) => {
    switch (n.key) {
      case 'available':
        return t('pill.available', { version: n.version });
      case 'downloading':
        return t('pill.downloading', { percent: formatPercent(n.fraction, locale) });
      case 'waiting':
        return t('pill.waiting');
      case 'installing':
        return t('pill.installing');
    }
  };
}
