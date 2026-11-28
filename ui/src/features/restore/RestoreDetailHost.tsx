/** Detail of a restore (Gantt per item + log) over any screen, mounted once at the root. */
import { RotateCcw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Dialog } from '@/design-system/primitives';
import { useLocale } from '@/lib/hooks';
import { useRestoreDetail } from '@/lib/ipc';
import { RestoreDetailBody } from './components/RestoreDetail';
import { formatMoment } from './model/format';
import { useRestoreUi } from './store';

export function RestoreDetailHost() {
  const { t } = useTranslation();
  const locale = useLocale();
  const id = useRestoreUi((s) => s.detailId);
  const openDetail = useRestoreUi((s) => s.openDetail);
  const q = useRestoreDetail(id);
  const d = q.data;
  return (
    <Dialog
      open={id !== null}
      onOpenChange={(open) => !open && openDetail(null)}
      size="xl"
      icon={<RotateCcw size={17} />}
      title={d ? t('restore.history.detailTitle', { date: formatMoment(d.summary.createdAt, locale) }) : t('restore.history.loading')}
      description={d ? `${d.summary.title} · ${t('restore.history.detailDescription', { id: d.summary.id })}` : undefined}
    >
      {id && <RestoreDetailBody restoreId={id} />}
    </Dialog>
  );
}
