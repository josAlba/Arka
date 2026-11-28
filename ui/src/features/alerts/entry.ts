/**
 * Entry points of the notification centre for the rest of the app: open the full view
 * (focused on an alert), and where "Ver" of each alert leads.
 */
import { navigate } from '@/app/router';
import { useContainersUi } from '@/features/containers/store';
import { useSchematicUi } from '@/features/schematic/store';
import type { AlertDto } from '@/lib/contracts-alerts';
import { openNotificationTarget } from '@/shell/notificationTarget';
import { useAlertsUi } from './store';

/** The full view, optionally focused on one alert. */
export function openAlerts(focusId?: string): void {
  useAlertsUi.getState().setPanelOpen(false);
  useAlertsUi.getState().focus(focusId ?? null);
  navigate('notifications');
}

/** The server panel of the schematic. */
function openServerPanel(serverId: string): void {
  navigate('schematic');
  useSchematicUi.getState().select({ kind: 'server', serverId, origin: null });
}

/** "Ver": the detail the alert is about (run, restore, version, server, container…). */
export function openAlertSubject(alert: AlertDto): void {
  useAlertsUi.getState().setPanelOpen(false);
  const p = alert.params;
  switch (alert.kind) {
    case 'runFailed':
      if (p.runId) return openNotificationTarget({ kind: 'run', runId: p.runId });
      break;
    case 'restoreFailed':
      if (p.restoreId) return openNotificationTarget({ kind: 'restore', restoreId: p.restoreId });
      break;
    case 'versionDamaged':
      if (p.versionId) return openNotificationTarget({ kind: 'version', versionId: p.versionId });
      break;
    case 'containerProblem':
      if (alert.serverId) {
        useContainersUi.getState().focusServer(alert.serverId);
        navigate('containers');
        return;
      }
      break;
    case 'retentionQuota':
    case 'missedSchedule':
      if (alert.planId) {
        navigate('schematic');
        useSchematicUi.getState().select({ kind: 'plan', planId: alert.planId, origin: null });
        return;
      }
      break;
    case 'lowSpace':
      if (!alert.serverId) {
        navigate('schematic');
        useSchematicUi.getState().select({ kind: 'mac', origin: null });
        return;
      }
      break;
    default:
      break;
  }
  if (alert.serverId) return openServerPanel(alert.serverId);
  navigate('notifications');
}
