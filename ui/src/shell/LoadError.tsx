/** A read model that failed to load: why, and a retry (instead of a skeleton forever or a false empty state). */
import { CircleAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';

export function LoadError({ error, onRetry }: { error: unknown; onRetry: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="mx-auto flex max-w-md flex-col items-center gap-3 py-16 text-center">
      <p role="alert" className="flex items-center gap-2 text-sm text-fg-2">
        <CircleAlert size={15} className="shrink-0 text-err" aria-hidden />
        {t('common.loadError', { message: errorText(t, error) })}
      </p>
      <Button onClick={onRetry}>{t('common.retry')}</Button>
    </div>
  );
}
