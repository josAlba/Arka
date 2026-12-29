/** "Reparar": only drawn for a version with a copy that is missing, damaged or undelivered. */
import { Wrench } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import type { VersionDto } from '@/lib/contracts';
import { useRepairVersion } from '../hooks/useRepairVersion';

export function RepairButton({ version, look = 'button', className }: { version: VersionDto; look?: 'button' | 'link'; className?: string }) {
  const { t } = useTranslation();
  const { available, pending, repair } = useRepairVersion(version);
  if (!available) return null;
  const label = pending ? t('ops.repair.running') : t('ops.repair.now');
  if (look === 'link') {
    return (
      <button
        type="button"
        onClick={repair}
        disabled={pending}
        title={t('ops.repair.hint')}
        className={cx('inline-flex items-center gap-1 text-[11px] font-medium text-info hover:underline disabled:opacity-50', className)}
      >
        <Wrench size={11} aria-hidden />
        {label}
      </button>
    );
  }
  return (
    <Button size="sm" className={className} icon={<Wrench size={13} aria-hidden />} disabled={pending} title={t('ops.repair.hint')} onClick={repair}>
      {label}
    </Button>
  );
}
