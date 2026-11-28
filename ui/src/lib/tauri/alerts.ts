/**
 * The space watch and the alerts over the generated `commands.*` (SDD §10.9, §10.10): the space watch and the
 * notification centre. The DTOs of the backend have the shapes of `contracts-alerts.ts`;
 * absent optional fields come as `null` and are removed.
 */
import { commands } from '@/bindings';
import type { AlertDto, AlertPageDto, AlertsBackend, SpaceOverviewDto, SpaceSubjectDto } from '@/lib/contracts-alerts';
import { withoutNulls } from './containers';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriAlerts(): AlertsBackend {
  return {
    getSpaceOverview: async (subject): Promise<SpaceOverviewDto> => withoutNulls(await call(commands.getSpaceOverview(subject ?? null))),
    setSpaceWatch: async (subject, enabled, policy) => {
      await call(commands.setSpaceWatch(subject, enabled, policy ?? null));
    },
    checkSpaceNow: async (subject): Promise<SpaceSubjectDto> => withoutNulls(await call(commands.checkSpaceNow(subject))),
    listAlerts: async (filter, page): Promise<AlertPageDto> => {
      const res = await call(
        commands.listAlerts(
          {
            openOnly: filter.openOnly ?? false,
            unreadOnly: filter.unreadOnly ?? false,
            kinds: filter.kinds ?? [],
            severities: filter.severities ?? [],
            serverId: filter.serverId ?? null,
            groupId: filter.groupId ?? null,
            planId: filter.planId ?? null,
            destinationId: null,
            search: filter.search?.trim() ? filter.search.trim() : null,
          },
          page,
        ),
      );
      const items: AlertDto[] = res.items.map((a) => withoutNulls(a));
      return { items, total: res.total };
    },
    getAlertSummary: () => call(commands.getAlertSummary()),
    markAlertsRead: (alertIds) => call(commands.markAlertsRead(alertIds ?? null)),
    resolveAlert: async (alertId) => {
      await call(commands.resolveAlert(alertId));
    },
    clearResolvedAlerts: () => call(commands.clearResolvedAlerts()),
  };
}
