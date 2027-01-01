/** Where a notification leads (`app://notification` toast, `app://navigate` click). */
import { navigate } from '@/app/router';
import { EMPTY_FILTERS, useCatalogUi } from '@/features/catalog/store';
import { useRestoreUi } from '@/features/restore/store';
import { useAlertsUi } from '@/features/alerts/store';
import { openUpdates } from '@/features/updates/store';
import type { NotificationTargetDto } from '@/lib/contracts-ops';

export function openNotificationTarget(target: NotificationTargetDto): void {
  switch (target.kind) {
    case 'alert':
      // The notification centre, focused on that alert (SDD §14.14).
      useAlertsUi.getState().setPanelOpen(false);
      useAlertsUi.getState().focus(target.alertId);
      navigate('notifications');
      return;
    case 'run':
      navigate('catalog');
      useCatalogUi.getState().setTab('activity');
      useCatalogUi.getState().openRun(target.runId);
      return;
    case 'version': {
      // The registry of copies, filtered to the damaged versions, with its report open.
      navigate('catalog');
      const ui = useCatalogUi.getState();
      ui.setTab('versions');
      ui.setFilters({ ...EMPTY_FILTERS, statuses: ['corrupt', 'missing'] });
      return;
    }
    case 'restore':
      navigate('restore');
      useRestoreUi.getState().openDetail(target.restoreId);
      return;
    case 'server':
      navigate('servers');
      return;
    case 'settings':
      navigate('settings');
      return;
    case 'updates':
      openUpdates();
      return;
    case 'alerts':
      useAlertsUi.getState().setPanelOpen(false);
      useAlertsUi.getState().focus(null);
      navigate('notifications');
      return;
    case 'ejectSource':
      navigate('destinations');
      return;
  }
}
