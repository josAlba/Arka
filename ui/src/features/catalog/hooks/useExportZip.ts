/** "Exportar como zip" (SDD §16.4): an incremental version as a plain zip in a folder that
 *  the user picks with the system dialog, to open it without Arka. */
import { useTranslation } from 'react-i18next';
import type { VersionDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useExportVersionAsZip } from '@/lib/ipc-destinations';
import { usePickFolder } from '@/lib/ipc-files';
import { useToasts } from '@/shell/toasts';
import { isIncremental } from '../model/rows';

export function useExportZip(v: Pick<VersionDto, 'id' | 'status' | 'format'>) {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const pick = usePickFolder();
  const mutation = useExportVersionAsZip();
  const pending = pick.isPending || mutation.isPending;
  const exportZip = async () => {
    let folder: string | null;
    try {
      folder = await pick.mutateAsync();
    } catch (e) {
      toast({ tone: 'err', text: t('catalog.version.exportZipFailed', { message: errorText(t, e) }) });
      return;
    }
    if (!folder) return;
    toast({ tone: 'info', text: t('catalog.version.exportZipRunning') });
    mutation.mutate(
      { versionId: v.id, folder },
      {
        onSuccess: (zip) => toast({ tone: 'ok', text: t('catalog.version.exportZipDone', { path: zip.path, files: zip.files }) }),
        onError: (e) => toast({ tone: 'err', text: t('catalog.version.exportZipFailed', { message: errorText(t, e) }) }),
      },
    );
  };
  return {
    available: isIncremental(v) && v.status === 'available',
    pending,
    exportZip: () => void exportZip(),
  };
}
