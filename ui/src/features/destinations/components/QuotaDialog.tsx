/**
 * The editor of the maximum space of a saved destination (SDD §6.11.3). Lowering the limit
 * under what Arka uses shows what would be freed (`freeOldest`) or which tasks could not store
 * their next copy (`stopAndWarn`) and asks to confirm.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, ConfirmDialog, Dialog } from '@/design-system/primitives';
import type { DestinationDto, DestinationQuotaDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useQuotaPreview, useSetDestinationQuota } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { QUOTA_DEBOUNCE_MS, useDebounced } from '../hooks/useDebounced';
import { QuotaEditor } from './QuotaEditor';

export function QuotaDialog({ destination: d, open, onOpenChange }: { destination: DestinationDto; open: boolean; onOpenChange: (open: boolean) => void }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const toast = useToasts((s) => s.push);
  const save = useSetDestinationQuota();
  const [value, setValue] = useState<DestinationQuotaDto | null>(d.quota ?? null);
  const [confirm, setConfirm] = useState(false);

  // Opening again starts from what is saved (adjusted while rendering).
  const [wasOpen, setWasOpen] = useState(open);
  if (wasOpen !== open) {
    setWasOpen(open);
    if (open) setValue(d.quota ?? null);
  }

  const settled = useDebounced(value, QUOTA_DEBOUNCE_MS);
  const preview = useQuotaPreview(open ? d.id : null, settled);
  const p = preview.data;
  const freeing = value?.whenFull === 'freeOldest' ? (p?.wouldFree.length ?? 0) : 0;
  const blocking = value?.whenFull === 'stopAndWarn' ? (p?.blockedPlans.length ?? 0) : 0;

  const commit = () =>
    save.mutate(
      { id: d.id, ...(value ? { quota: value } : {}) },
      {
        onSuccess: () => {
          setConfirm(false);
          onOpenChange(false);
          toast({ tone: 'ok', text: value ? t('quota.saved') : t('quota.removed') });
        },
        onError: (e) => {
          setConfirm(false);
          toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) });
        },
      },
    );

  return (
    <>
      <Dialog
        open={open}
        onOpenChange={onOpenChange}
        title={t('quota.title', { name: d.name })}
        size="md"
        footer={
          <>
            <Button variant="ghost" onClick={() => onOpenChange(false)}>
              {tr('common.cancel')}
            </Button>
            <Button
              variant="primary"
              disabled={save.isPending}
              data-testid="quota-save"
              onClick={() => (freeing > 0 || blocking > 0 ? setConfirm(true) : commit())}
            >
              {freeing > 0 ? t('quota.saveAndFree', { count: freeing }) : t('quota.save')}
            </Button>
          </>
        }
      >
        <QuotaEditor disk={d} destinationId={d.id} value={value} onChange={setValue} objectStorage={d.kind === 's3Compatible'} />
      </Dialog>
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={t('quota.confirmTitle', { name: d.name })}
        confirmLabel={freeing > 0 ? t('quota.saveAndFree', { count: freeing }) : t('quota.save')}
        pending={save.isPending}
        onConfirm={commit}
      >
        {freeing > 0
          ? t('quota.confirmFree', { count: freeing, size: formatBytes(p?.freedBytes ?? 0, locale) })
          : t('quota.confirmBlock', { count: blocking })}
      </ConfirmDialog>
    </>
  );
}
