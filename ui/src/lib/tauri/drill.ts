/** The restore drills over the generated `commands.*` (SDD §10.11). */
import { commands } from '@/bindings';
import type { DrillBackend, DrillDto, DrillSettingsDto, DrillStatusDto } from '@/lib/contracts-drill';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

/** `null` → absent, recursively (the contract of the UI uses optional fields). */
function clean<T>(value: unknown): T {
  if (Array.isArray(value)) return value.map((v) => clean(v)) as T;
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, v]) => v !== null)
        .map(([k, v]) => [k, clean(v)]),
    ) as T;
  }
  return value as T;
}

export function createTauriDrill(): DrillBackend {
  return {
    startDrill: (versionId) => call(commands.startDrill(versionId)),
    cancelDrill: async (drillId) => {
      await call(commands.cancelDrill(drillId));
    },
    getDrillStatus: async () => clean<DrillStatusDto>(await call(commands.getDrillStatus())),
    listDrills: async (query) => {
      const page = await call(
        commands.listDrills({
          planId: query.planId ?? null,
          versionId: query.versionId ?? null,
          page: query.page ?? 0,
          pageSize: query.pageSize ?? null,
        }),
      );
      return { items: clean<DrillDto[]>(page.items), total: page.total, offset: page.page * page.pageSize };
    },
    getDrillSettings: async () => clean<DrillSettingsDto>(await call(commands.getDrillSettings())),
    updateDrillSettings: async (input) => {
      await call(commands.updateDrillSettings({ enabled: input.enabled, everyDays: input.everyDays, testServerId: input.testServerId ?? null }));
    },
    setPlanDrill: async (input) => {
      await call(
        commands.setPlanDrill({
          planId: input.planId,
          cadence: { mode: input.cadence.mode, everyDays: input.cadence.everyDays ?? null },
          testServer: { mode: input.testServer.mode, serverId: input.testServer.serverId ?? null },
        }),
      );
    },
  };
}
