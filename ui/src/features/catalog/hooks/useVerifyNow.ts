/** "Verificar ahora" (RF-22): recomputes the SHA-256 of a version and toasts what it found. */
import { useTranslation } from 'react-i18next';
import type { VersionDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useVerifyVersion } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';

export function useVerifyNow(v: Pick<VersionDto, 'id' | 'file' | 'status'>) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const mutation = useVerifyVersion();
  const verify = () =>
    mutation.mutate(v.id, {
      onSuccess: (r) => {
        if (r.status === 'available') {
          toast({ tone: 'ok', text: r.index === 'repaired' ? t('ops.verify.indexRepaired', { file: v.file }) : t('ops.verify.available', { file: v.file }) });
        } else {
          toast({ tone: r.status === 'deleted' ? 'neutral' : 'err', text: t(`ops.verify.${r.status}`, { file: v.file }) });
        }
      },
      onError: (e) => toast({ tone: 'err', text: t('ops.verify.failed', { message: errorText(t, e) }) }),
    });
  return { verify, pending: mutation.isPending, available: v.status !== 'deleted' };
}
