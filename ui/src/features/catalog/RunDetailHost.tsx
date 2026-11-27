/** Run detail (Gantt of phases + log) over any screen, mounted once at the root. */
import { ScrollText } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Dialog } from '@/design-system/primitives';
import { useRunDetail } from '@/lib/ipc';
import { RunDetailBody } from './components/RunDetail';
import { useCatalogUi } from './store';

export function RunDetailHost() {
  const { t } = useTranslation();
  const runId = useCatalogUi((s) => s.runId);
  const openRun = useCatalogUi((s) => s.openRun);
  const q = useRunDetail(runId);
  const run = q.data;
  return (
    <Dialog
      open={runId !== null}
      onOpenChange={(open) => !open && openRun(null)}
      size="xl"
      icon={<ScrollText size={17} />}
      title={run ? t('catalog.run.title', { task: run.planName, server: run.serverName }) : t('catalog.run.loading')}
      description={runId ? t('catalog.run.description', { id: runId }) : undefined}
    >
      {runId && <RunDetailBody runId={runId} />}
    </Dialog>
  );
}
