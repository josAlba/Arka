/**
 * Confirmation of `DeleteVersion`: the file leaves this Mac, the entry stays in
 * the log as "Eliminada". A protected version must be unprotected first.
 */
import { PinOff, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { ConfirmDialog } from '@/design-system/primitives';
import type { VersionDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDeleteVersion, usePinVersion } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';

export function DeleteVersionDialog({ version, onClose }: { version: VersionDto | null; onClose: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const del = useDeleteVersion();
  const pin = usePinVersion();
  const toast = useToasts((s) => s.push);
  const v = version;
  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });

  if (v?.pinned) {
    return (
      <ConfirmDialog
        open
        onOpenChange={(open) => !open && onClose()}
        title={t('catalog.confirmDelete.pinnedTitle', { file: v.file })}
        icon={<PinOff size={17} />}
        tone="primary"
        confirmLabel={t('catalog.confirmDelete.unpin')}
        pending={pin.isPending}
        onConfirm={() =>
          pin.mutate(
            { versionId: v.id, pinned: false },
            {
              onSuccess: () => {
                toast({ tone: 'neutral', text: t('catalog.version.unpinned') });
                onClose();
              },
              onError: fail,
            },
          )
        }
      >
        {t('catalog.confirmDelete.pinnedBody')}
      </ConfirmDialog>
    );
  }

  return (
    <ConfirmDialog
      open={v !== null}
      onOpenChange={(open) => !open && onClose()}
      title={v ? t('catalog.confirmDelete.title', { file: v.file }) : ''}
      icon={<Trash2 size={17} className="text-err" />}
      confirmLabel={t('catalog.confirmDelete.confirm')}
      pending={del.isPending}
      onConfirm={() =>
        v &&
        del.mutate(v.id, {
          onSuccess: () => {
            toast({ tone: 'neutral', text: t('catalog.version.deleted', { file: v.file }) });
            onClose();
          },
          onError: (e) => {
            fail(e);
            onClose();
          },
        })
      }
    >
      {v && (
        <>
          <p>{t('catalog.confirmDelete.body', { size: formatBytes(v.storedSize, locale) })}</p>
          <p className="tnum mt-3 rounded-sm bg-hover px-3 py-2 text-xs text-fg-2">
            {t('catalog.confirmDelete.task', { task: `${v.serverName} · ${v.planName}`, date: formatDateTime(v.createdAt, locale) })}
          </p>
        </>
      )}
    </ConfirmDialog>
  );
}
