/**
 * `Backend` over Tauri: the generated `commands.*` (invoke) and `events.*`
 * (listen) of `bindings.ts`, translated by the pure mappers of `./mappers` so
 * the screens keep speaking the contracts of `lib/contracts.ts`.
 *
 * Composite operations (a UI call that takes several backend calls):
 * - `listPlans`: `ListPlans` (definitions included) + `GetSchematic` (size, items, max
 *   versions); `GetPlan` only for a summary without its definition (older backend).
 * - `listServers`: `ListServers` (access details included) + `ListPlans` (task ids);
 *   `GetServer` only for a summary without its access details.
 * - `updatePlan`: `GetPlan`, then only what changed: `UpdatePlan`, `ChangeRetention`, `EnablePlan`/`DisablePlan`.
 * - `updateServer`: `GetServer`, then `AddAccess`… → `UpdateServer` → `RemoveAccess`… (→ `MoveServerToGroup`).
 * - `listVersions`/`listActivity`: one query per server × task × kind (see `mappers/catalog`).
 * - `previewRetention`: the 90-day simulation is client-side (`lib/retention`);
 *   editing, `PreviewRetention` evaluates the real versions of the task.
 */
import { convertFileSrc } from '@tauri-apps/api/core';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { commands, events, type AppInfoDto, type IpcError, type Page } from '@/bindings';
import type { Backend, BackendCapabilities, Unsubscribe } from '@/lib/ipc';
import { BackendError } from '@/lib/errors';
import { simulateRetentionPreview } from '@/lib/retention';
import type { PageDto, PageRequestDto } from '@/lib/contracts';
import {
  accessTestFailure,
  accessTestFromBackend,
  activityFiltersToBackend,
  activityPageFromBackend,
  appearanceToBackend,
  browseRequestToBackend,
  browseResultFromBackend,
  bytesToBase64,
  createPlanToBackend,
  sameTargets,
  targetsFromBackend,
  targetsToBackend,
  diagnosticsFromBackend,
  fileSelectionFromBackend,
  fileSelectionRequestToBackend,
  groupRunFromBackend,
  isIpcError,
  MAX_PAGE_SIZE,
  mergeActivityPages,
  mergePages,
  newerVersionFirst,
  pageFromBackend,
  pageToBackend,
  planDetailFromBackend,
  planEditToBackend,
  planFromBackend,
  readModelInvalidatedFromBackend,
  registerServerToBackend,
  repositoryStatusFromBackend,
  retentionToBackend,
  runDetailFromBackend,
  runOutcomeFilterToBackend,
  runOutcomeFromBackend,
  runProgressFromBackend,
  runStateFromBackend,
  scheduleToBackend,
  schematicFromBackend,
  serverEditToBackend,
  serverFromBackend,
  serverFromSummary,
  serverGroupFromBackend,
  storedFingerprint,
  serverHealthFromBackend,
  settingsFromBackend,
  type LoginItemRead,
  settingsPatchToBackend,
  toBackendError,
  versionFiltersToBackend,
  versionFromBackend,
  previewRestoreToBackend,
  restoreDetailFromBackend,
  restorePlanFromBackend,
  restorePreviewFromBackend,
  restoreProgressFromBackend,
  restoreStateFromBackend,
  restoreSummaryFromBackend,
  startRestoreToBackend,
  versionContentsFromBackend,
  compareToBackend,
  comparisonFromBackend,
  exportedReportFromBackend,
  searchFilesFromBackend,
  searchFilesToBackend,
  versionFilesFromBackend,
  versionReportFromBackend,
} from './mappers';
import { createTauriExplorer } from './explorer';
import { createTauriContainers } from './containers';
import { createTauriFiles } from './files';
import { createTauriGit } from './git';
import { createTauriDatabases } from './databases';
import { createTauriAlerts } from './alerts';
import { createTauriDestinations } from './destinations';
import { createTauriTray } from './tray';
import { createTauriUpdates } from './updates';
import { createTauriUiPrefs } from './uiPrefs';
import { createTauriBandwidth } from './bandwidth';
import { createTauriStats } from './stats';
import { createTauriDaily } from './daily';
import { createTauriDrill } from './drill';
import { createTauriOps } from './ops';
import { createTauriTerminal } from './terminal';

/** What the real backend supports today. */
export const TAURI_CAPABILITIES: BackendCapabilities = {
  revealInFinder: true,
  testUnsavedAccess: false,
  notifications: true,
  serverConcurrencyOverrides: true,
  runLogRetention: true,
};

/** Awaits a command and turns its `IpcError` into a `BackendError`. */
async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

/** `listen()` is async; `Unsubscribe` is not: unlisten as soon as it resolves. */
function subscribe(listen: () => Promise<UnlistenFn>): Unsubscribe {
  let unlisten: UnlistenFn | null = null;
  let closed = false;
  listen().then(
    (fn) => {
      if (closed) fn();
      else unlisten = fn;
    },
    (error: unknown) => console.error('[arka] cannot listen to a backend event', error),
  );
  return () => {
    closed = true;
    unlisten?.();
    unlisten = null;
  };
}

/** The first `count` items of a query, in pages of the backend. */
async function firstItems<F, B>(filter: F, count: number, fetch: (f: F, p: { page: number; pageSize: number }) => Promise<Page<B>>) {
  const items: B[] = [];
  for (let page = 0; ; page++) {
    const res = await fetch(filter, { page, pageSize: MAX_PAGE_SIZE });
    items.push(...res.items);
    if (res.items.length < MAX_PAGE_SIZE || items.length >= count || items.length >= res.total) return { items, total: res.total };
  }
}

/** A page of the UI over one or several backend queries. */
async function page<F, B, T>(
  filters: F[],
  req: PageRequestDto,
  fetch: (f: F, p: { page: number; pageSize: number }) => Promise<Page<B>>,
  map: (item: B) => T,
  newerFirst: (a: T, b: T) => number,
): Promise<PageDto<T>> {
  const single = filters.length === 1 ? filters[0] : undefined;
  const aligned = pageToBackend(req);
  if (single !== undefined && aligned) return pageFromBackend(await fetch(single, aligned), map);
  const parts = await Promise.all(
    filters.map(async (f) => {
      const { items, total } = await firstItems(f, req.offset + req.limit, fetch);
      return { items: items.map(map), total };
    }),
  );
  return mergePages(parts, req, newerFirst);
}

export function createTauriBackend(): Backend {
  // Default paths of the app (staging) do not change while it runs.
  let appInfo: Promise<AppInfoDto> | null = null;
  const getAppInfo = () => {
    appInfo ??= call(commands.getAppInfo()).catch((e: unknown) => {
      appInfo = null;
      throw e;
    });
    return appInfo;
  };

  return {
    capabilities: TAURI_CAPABILITIES,
    // Data explorer of a dump (SDD §14.13).
    ...createTauriExplorer(subscribe),
    // Containers tab (ADR-010).
    ...createTauriContainers(subscribe),
    // Server file explorer (SDD §14.12).
    ...createTauriFiles(subscribe),
    // Terminal (SDD §14.11): binary channels.
    ...createTauriTerminal(),
    // Git on the servers (SDD §14.10).
    ...createTauriGit(),
    ...createTauriDatabases(),
    // Space watch and notification centre (SDD §10.9, §10.10).
    ...createTauriAlerts(),
    ...createTauriTray(),
    // Automatic updates (SDD §16.3).
    ...createTauriUpdates(subscribe),
    // Destinations (SDD §6.11).
    ...createTauriDestinations(),
    ...createTauriDaily(),
    // Restore drills (SDD §10.11).
    ...createTauriDrill(),
    // Interface preferences (SDD §14.3 "Disposición personal").
    ...createTauriUiPrefs(),
    // Bandwidth limits (SDD §10.17).
    ...createTauriBandwidth(),
    // Charts (SDD §9.3).
    ...createTauriStats(),

    getSchematic: async () => schematicFromBackend(await call(commands.getSchematic())),
    getPlanDetail: async (planId) => planDetailFromBackend(await call(commands.getPlanDetail(planId))),
    runPlanNow: (planId) => call(commands.runPlanNow(planId)),
    cancelRun: async (runId) => {
      await call(commands.cancelRun(runId));
    },
    setPlanEnabled: async (planId, enabled) => {
      await call(enabled ? commands.enablePlan(planId) : commands.disablePlan(planId));
    },
    pinVersion: async (versionId, pinned) => {
      await call(pinned ? commands.pinVersion(versionId) : commands.unpinVersion(versionId));
    },
    deleteVersion: async (versionId) => {
      await call(commands.deleteVersion(versionId));
    },
    revealInFinder: async (versionId) => {
      await call(commands.revealInFinder(versionId));
    },

    // --- Tasks -------------------------------------------------------------------------
    listPlans: async () => {
      const [summaries, schematic] = await Promise.all([call(commands.listPlans(null, null)), call(commands.getSchematic())]);
      // Fallback: only summaries without their definition cost a `GetPlan`.
      const definitions = await Promise.all(summaries.map((s) => s.definition ?? call(commands.getPlan(s.id))));
      const resources = new Map(schematic.resources.map((r) => [r.id, r]));
      return summaries.map((s, i) => {
        const definition = definitions[i];
        if (!definition) throw new BackendError('plan_not_found');
        return planFromBackend(s, definition, resources.get(s.id));
      });
    },
    createPlan: async (input) => {
      const id = await call(commands.createPlan(createPlanToBackend(input)));
      // The destinations go right after (a new task starts with Este Mac only).
      if (input.targets && input.targets.length > 0) await call(commands.changePlanTargets(id, targetsToBackend(input.targets)));
      return id;
    },
    updatePlan: async (planId, input) => {
      const current = await call(commands.getPlan(planId));
      const edit = planEditToBackend(current, input);
      if (edit.update) await call(commands.updatePlan(edit.update));
      if (input.targets && input.targets.length > 0 && !sameTargets(input.targets, targetsFromBackend(current.targets))) {
        await call(commands.changePlanTargets(planId, targetsToBackend(input.targets)));
      }
      if (edit.retention) await call(commands.changeRetention(planId, edit.retention));
      if (edit.enabled !== null) await call(edit.enabled ? commands.enablePlan(planId) : commands.disablePlan(planId));
    },
    changeRetention: async (planId, policy) => {
      await call(commands.changeRetention(planId, retentionToBackend(policy)));
    },
    duplicatePlan: (planId) => call(commands.duplicatePlan(planId)),
    deletePlan: async (planId) => {
      await call(commands.deletePlan(planId));
    },

    // --- Servers -----------------------------------------------------------------------
    listServers: async () => {
      const [summaries, plans] = await Promise.all([call(commands.listServers(null)), call(commands.listPlans(null, null))]);
      const planIds = new Map<string, string[]>();
      for (const p of plans) planIds.set(p.serverId, [...(planIds.get(p.serverId) ?? []), p.id]);
      // Fallback: only summaries without their access details cost a `GetServer`.
      return Promise.all(
        summaries.map(async (s) =>
          s.accessDetails ? serverFromSummary(s, s.accessDetails, planIds.get(s.id) ?? []) : serverFromBackend(await call(commands.getServer(s.id))),
        ),
      );
    },
    getServer: async (serverId) => serverFromBackend(await call(commands.getServer(serverId))),
    registerServer: (input) => call(commands.registerServer(registerServerToBackend(input))),
    updateServer: async (serverId, input) => {
      const edit = serverEditToBackend(await call(commands.getServer(serverId)), input);
      for (const access of edit.add) await call(commands.addAccess(serverId, access));
      await call(commands.updateServer(edit.update));
      for (const kind of edit.remove) await call(commands.removeAccess(serverId, kind));
      if (edit.moveTo !== undefined) await call(commands.moveServerToGroup(serverId, edit.moveTo));
    },
    removeServer: async (serverId) => {
      await call(commands.removeServer(serverId));
    },
    testAccess: async ({ serverId, access, tunnelOnly }) => {
      // The backend tests what is stored: the editor saves before testing.
      if (!serverId) throw new BackendError('access_not_saved');
      // The key it already trusts: SFTP, the tunnel of a database or an FTPS certificate.
      const stored =
        access.kind === 'local'
          ? undefined
          : storedFingerprint((await call(commands.getServer(serverId))).accesses.find((a) => a.kind === access.kind));
      try {
        // "Probar SSH": only the tunnel of a database access (`TestTunnel`).
        const database = access.kind === 'mysql' || access.kind === 'postgres' || access.kind === 'mongo';
        const tested = tunnelOnly && database
          ? await commands.testTunnel(serverId, access.kind)
          : await commands.testAccess(serverId, access.kind);
        return accessTestFromBackend(tested, stored, database && (tunnelOnly === true || ('tunnel' in access && access.tunnel !== undefined)));
      } catch (error) {
        if (isIpcError(error) && error.code === 'connector') return accessTestFailure(error as IpcError);
        throw toBackendError(error);
      }
    },
    trustHostKey: async ({ serverId, fingerprint, access, jump }) => {
      if (!serverId) throw new BackendError('access_not_saved');
      await call(commands.trustHostKey(serverId, fingerprint, access ?? null, jump ?? false));
    },
    browseSource: async (req) => browseResultFromBackend(await call(commands.browseSource(browseRequestToBackend(req)))),
    previewFileSelection: async (req) =>
      fileSelectionFromBackend(await call(commands.previewFileSelection(fileSelectionRequestToBackend(req)))),

    // --- Server groups -----------------------------------------------------------------
    listServerGroups: async () => (await call(commands.listServerGroups())).map(serverGroupFromBackend),
    createServerGroup: (name, color) => call(commands.createServerGroup(name.trim(), color ?? null)),
    renameServerGroup: async (groupId, name) => {
      await call(commands.renameServerGroup(groupId, name.trim()));
    },
    setServerGroupAppearance: async (groupId, appearance) => {
      await call(commands.setServerGroupAppearance(groupId, appearanceToBackend(appearance)));
    },
    reorderServerGroups: async (groupIds) => {
      await call(commands.reorderServerGroups(groupIds));
    },
    deleteServerGroup: async (groupId) => {
      await call(commands.deleteServerGroup(groupId));
    },
    moveServerToGroup: async (serverId, groupId) => {
      await call(commands.moveServerToGroup(serverId, groupId));
    },
    runServerGroupNow: async (groupId) => groupRunFromBackend(await call(commands.runServerGroupNow(groupId))),
    setServerGroupPlansEnabled: async (groupId, enabled) => {
      await call(enabled ? commands.enableServerGroupPlans(groupId) : commands.disableServerGroupPlans(groupId));
    },

    // --- Appearance ----------------------------------------------------------------------
    setServerAppearance: async (serverId, appearance) => {
      await call(commands.setServerAppearance(serverId, appearanceToBackend(appearance)));
    },
    uploadImage: (bytes) => call(commands.uploadImage(bytesToBase64(bytes))),
    // Served by the `arka-image://` scheme: cached by the webview, one IPC per image.
    imageUrl: (imageId) => convertFileSrc(imageId, 'arka-image'),

    // --- Previews ----------------------------------------------------------------------
    previewSchedule: async (schedule) => {
      if (schedule.kind === 'manual') return [];
      try {
        return (await commands.previewSchedule(scheduleToBackend(schedule), 5)).nextRuns;
      } catch (error) {
        // An invalid schedule has no fires (the wizard shows why).
        if (isIpcError(error) && error.code === 'validation') return [];
        throw toBackendError(error);
      }
    },
    previewRetention: async (req) => {
      const real = req.planId ? await call(commands.previewRetention(req.planId, retentionToBackend(req.policy))) : null;
      const preview = simulateRetentionPreview({
        policy: req.policy,
        schedule: req.schedule,
        now: Date.now(),
        days: req.days,
        versionBytes: req.versionBytes ?? real?.items[0]?.storedSize,
      });
      return real
        ? { ...preview, current: { deleteCount: real.deletedCount, freedBytes: real.deletedBytes, keepCount: real.keptCount } }
        : preview;
    },

    // --- Registro ----------------------------------------------------------------------
    listVersions: (filter, req) =>
      page(versionFiltersToBackend(filter), req, (f, p) => call(commands.listVersions(f, p)), versionFromBackend, newerVersionFirst),
    listActivity: async (filter, cursor, limit) => {
      const filters = activityFiltersToBackend(filter);
      if (filters.length === 0) return { items: [], hasMore: false };
      const parts = await Promise.all(
        filters.map(async (f) => activityPageFromBackend(await call(commands.listActivity(f, { limit, cursor })))),
      );
      const single = parts.length === 1 ? parts[0] : undefined;
      return single ?? mergeActivityPages(parts, limit);
    },
    listRunOutcomes: async (filter) => (await call(commands.listRunOutcomes(runOutcomeFilterToBackend(filter)))).map(runOutcomeFromBackend),
    getRunDetail: async (runId) => runDetailFromBackend(await call(commands.getRunDetail(runId)), Date.now()),

    // --- Settings ----------------------------------------------------------------------
    getSettings: async () => {
      const [settings, verification, launchAtLogin, app] = await Promise.all([
        call(commands.getSettings()),
        call(commands.getVerificationStatus()),
        // The plugin is the truth (never a cached copy); if it cannot be read (a managed or
        // sandboxed system), the switch shows why instead of breaking the whole screen.
        call(commands.getLaunchAtLogin()).then(
          (enabled): LoginItemRead => ({ ok: true, enabled }),
          (e: unknown): LoginItemRead => ({ ok: false, error: e instanceof Error ? e.message : String(e) }),
        ),
        getAppInfo(),
      ]);
      // The schedule comes with the settings; the pass in flight with GetVerificationStatus.
      return settingsFromBackend({ ...settings, verification }, launchAtLogin, app);
    },
    updateSettings: async (patch) => {
      const edit = settingsPatchToBackend(patch, await getAppInfo());
      if (!edit.update && edit.launchAtLogin === undefined) {
        if (edit.unsupported.length > 0) throw new BackendError('unsupported', undefined, edit.unsupported.join(', '));
        return;
      }
      if (edit.update) await call(commands.updateSettings(edit.update));
      if (edit.launchAtLogin !== undefined) await call(commands.setLaunchAtLogin(edit.launchAtLogin));
    },
    getDiagnostics: async () => diagnosticsFromBackend(await call(commands.getDiagnostics())),

    // --- Events ------------------------------------------------------------------------
    onRunProgress: (listener) => subscribe(() => events.runProgress.listen((e) => listener(runProgressFromBackend(e.payload)))),
    onRunState: (listener) => subscribe(() => events.runState.listen((e) => listener(runStateFromBackend(e.payload)))),
    onServerHealth: (listener) => subscribe(() => events.serverHealth.listen((e) => listener(serverHealthFromBackend(e.payload)))),
    onRepositoryStatus: (listener) =>
      subscribe(() => events.repositoryStatus.listen((e) => listener(repositoryStatusFromBackend(e.payload)))),
    onReadModelInvalidated: (listener) =>
      subscribe(() => events.readmodelInvalidated.listen((e) => listener(readModelInvalidatedFromBackend(e.payload)))),

    // --- Restores ------------------------------------------------------------------------
    getRestorePlan: async (serverId, at) => restorePlanFromBackend(await call(commands.getRestorePlan({ serverId, at: at ?? null }))),
    getVersionContents: async (versionId, dir) =>
      versionContentsFromBackend(await call(commands.getVersionContents({ versionId, dir: dir ?? null }))),
    previewRestore: async (req) => restorePreviewFromBackend(await call(commands.previewRestore(previewRestoreToBackend(req)))),
    startRestore: (req) => call(commands.startRestore(startRestoreToBackend(req))),
    cancelRestore: async (restoreId) => {
      await call(commands.cancelRestore(restoreId));
    },
    listRestores: async (filter, req) => {
      const aligned = pageToBackend(req) ?? { page: 0, pageSize: Math.min(MAX_PAGE_SIZE, req.offset + req.limit) };
      const res = await call(commands.listRestores({ serverId: filter.serverId ?? null, page: aligned.page, pageSize: aligned.pageSize }));
      const out = pageFromBackend(res, restoreSummaryFromBackend);
      // Not aligned to a backend page: cut the requested window out of the first page.
      return out.offset === req.offset ? out : { ...out, items: out.items.slice(req.offset, req.offset + req.limit), offset: req.offset };
    },
    getRestoreDetail: async (restoreId) => restoreDetailFromBackend(await call(commands.getRestoreDetail(restoreId))),
    onRestoreProgress: (listener) => subscribe(() => events.restoreProgress.listen((e) => listener(restoreProgressFromBackend(e.payload)))),
    onRestoreState: (listener) => subscribe(() => events.restoreState.listen((e) => listener(restoreStateFromBackend(e.payload)))),

    // --- Version index -------------------------------------------------------------------
    getVersionReport: async (versionId) => versionReportFromBackend(await call(commands.getVersionReport({ versionId }))),
    listVersionFiles: async (versionId, dir) =>
      versionFilesFromBackend(await call(commands.listVersionFiles({ versionId, dir: dir ?? null }))),
    searchFiles: async (req) => searchFilesFromBackend(await call(commands.searchFiles(searchFilesToBackend(req)))),
    compareVersions: async (req) => comparisonFromBackend(await call(commands.compareVersions(compareToBackend(req)))),
    exportVersionReport: async (versionId) => exportedReportFromBackend(await call(commands.exportVersionReport({ versionId }))),

    // --- Operations (SDD §10.8) ----------------------------------------------------------
    ...createTauriOps(call, subscribe),
  };
}
