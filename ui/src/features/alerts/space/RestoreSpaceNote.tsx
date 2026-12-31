/**
 * The free space where a restore writes (SDD §10.9, §14.9): an amber warning when what
 * it writes does not fit ("Se escribirán 6,2 GB y quedan 4,1 GB en /var/www"), and the free
 * space otherwise, when it could be measured.
 */
import { AlertTriangle, HardDrive } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { RestoreItemPreviewDto } from '@/lib/contracts-restore';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';

export function RestoreSpaceNote({ preview, compact = false }: { preview: RestoreItemPreviewDto | undefined; compact?: boolean }) {
  const { t } = useTranslation('alerts');
  const locale = useLocale();
  if (!preview || preview.problemKey || preview.freeBytes === undefined || !preview.spacePath) return null;
  const free = formatBytes(preview.freeBytes, locale);
  if (preview.insufficientSpace) {
    return (
      <p role="alert" data-testid="restore-space-warning" className="flex items-start gap-2 rounded-md border border-warn/40 bg-tint-warn px-3 py-2 text-xs text-warn">
        <AlertTriangle size={14} aria-hidden className="mt-px shrink-0" />
        <span className="text-fg-1">{t('restore.insufficient', { bytes: formatBytes(preview.bytes, locale), free, path: preview.spacePath })}</span>
      </p>
    );
  }
  if (compact) return null;
  return (
    <p className="flex items-center gap-1.5 text-xs text-fg-3" data-testid="restore-space-free">
      <HardDrive size={12} aria-hidden />
      <span className="tnum">{t('restore.free', { free, path: preview.spacePath })}</span>
    </p>
  );
}
