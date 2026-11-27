/**
 * "Copiar ahora" with run conditions (SDD §10.13): a manual copy is never held back, but when
 * a condition of its task is not met (on battery, metered network, another Wi-Fi) the user is
 * asked first. `guardRunNow` checks and either runs or opens the single `<CopyNowGuard />`
 * mounted at the root.
 */
import { BatteryLow } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { ConfirmDialog } from '@/design-system/primitives';
import { useCopyGuard } from '../copyGuard';

export function CopyNowGuard() {
  const { t } = useTranslation('daily');
  const pending = useCopyGuard((s) => s.pending);
  const close = () => useCopyGuard.setState({ pending: null });
  return (
    <ConfirmDialog
      open={pending !== null}
      onOpenChange={(open) => !open && close()}
      title={t('conditions.copyAnyway.title', { name: pending?.name ?? '' })}
      icon={<BatteryLow size={18} className="text-warn" aria-hidden />}
      tone="primary"
      confirmLabel={t('conditions.copyAnyway.confirm')}
      onConfirm={() => {
        const run = pending?.run;
        close();
        run?.();
      }}
    >
      {pending && t('conditions.copyAnyway.body', { reason: t(`conditions.unmetLong.${pending.reason}`) })}
    </ConfirmDialog>
  );
}
