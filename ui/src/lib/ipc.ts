/**
 * The only door between the UI and the backend (AGENTS.md §5.2).
 *
 * - `Backend` is the port. `lib/tauri` implements it on top of the generated
 *   bindings (`commands.*` + `events.*`, through pure mappers); `lib/mock`
 *   simulates a live backend in the browser. Inside the Tauri webview the real
 *   one is used automatically; `VITE_BACKEND=mock|tauri` forces either.
 * - Queries are react-query hooks (`useXxx`), commands are mutations.
 * - `useBackendEvents()` is mounted ONCE at the root and fans the events out to
 *   zustand (ephemeral live state) and react-query (read models).
 */
import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import type {
  AccessTestResultDto,
  ActivityCursorDto,
  ActivityPageDto,
  AppearanceDto,
  ActivityFilterDto,
  BrowseRequestDto,
  BrowseResultDto,
  DiagnosticsDto,
  FileSelectionPreviewDto,
  FileSelectionRequestDto,
  GroupRunResultDto,
  IdentityColor,
  PageDto,
  PageRequestDto,
  PlanDto,
  PlanInputDto,
  PlanUpdateDto,
  RetentionPolicyDto,
  RetentionPreviewDto,
  RetentionPreviewRequestDto,
  RunDetailDto,
  RunOutcomeDto,
  RunOutcomeFilterDto,
  ScheduleDto,
  ServerDto,
  ServerGroupDto,
  ServerInputDto,
  SettingsDto,
  SettingsPatchDto,
  TestAccessInputDto,
  TrustHostKeyInputDto,
  UploadedImageDto,
  VersionDto,
  VersionFilterDto,
  PlanDetailDto,
  ReadModelInvalidatedEvent,
  RepositoryStatusEvent,
  RunProgressDto,
  RunStateEvent,
  SchematicDto,
  ServerHealthEvent,
} from './contracts';
import type {
  RestoreDetailDto,
  RestoreFilterDto,
  RestorePlanDto,
  RestorePreviewDto,
  RestorePreviewRequestDto,
  RestoreProgressDto,
  RestoreStateEvent,
  RestoreSummaryDto,
  StartRestoreDto,
  VersionContentsDto,
} from './contracts-restore';
import type {
  CompareRequestDto,
  ExportedReportDto,
  SearchFilesDto,
  SearchFilesRequestDto,
  VersionComparisonDto,
  VersionFilesDto,
  VersionReportDto,
} from './contracts-index';
import type { ExplorerBackend } from './contracts-explorer';
/** The Containers tab (ADR-010): `contracts-containers.ts`, hooks in `ipc-containers.ts`. */
import type { ContainersBackend } from './contracts-containers';
/** The terminal (SDD §14.11): `contracts-terminal.ts`, hooks in `features/terminal`. */
import type { TerminalBackend } from './contracts-terminal';
/** Git on the servers (SDD §14.10): `contracts-git.ts`, hooks in `ipc-git.ts`. */
import type { GitBackend } from './contracts-git';
import type { DatabasesBackend } from './contracts-databases';
/** The server file explorer (SDD §14.12): `contracts-files.ts`, hooks in `ipc-files.ts`. */
import type { FilesBackend } from './contracts-files';
/** Space watch and notification centre (SDD §10.9, §10.10): `contracts-alerts.ts`, hooks in `ipc-alerts.ts`. */
import type { AlertsBackend } from './contracts-alerts';
/** Arka in the background (SDD §14.15): `contracts-tray.ts`, hooks in `ipc-tray.ts`. */
import type { TrayBackend } from './contracts-tray';
/** Automatic updates (SDD §16.3): `contracts-updates.ts`, hooks in `ipc-updates.ts`. */
import type { UpdatesBackend } from './contracts-updates';
/** Destinations (SDD §6.11): `contracts-destinations.ts`, hooks in `ipc-destinations.ts`. */
import type { DestinationsBackend } from './contracts-destinations';
/** Daily operations (SDD §10.12–§10.14): `contracts-daily.ts`, hooks in `ipc-daily.ts`. */
import type { DailyBackend } from './contracts-daily';
/** Interface preferences (SDD §14.3): `contracts-ui-prefs.ts`, hooks in `ipc-ui-prefs.ts`. */
import type { UiPrefsBackend } from './contracts-ui-prefs';
import type { BandwidthBackend } from './contracts-bandwidth';
/** Restore drills (SDD §10.11): `contracts-drill.ts`, hooks in `ipc-drill.ts`. */
import type { DrillBackend } from './contracts-drill';
import type { StatsBackend } from './contracts-stats';
import type {
  AppNavigatePayload,
  AppNotificationPayload,
  ExportConfigRequestDto,
  ExportConfigResultDto,
  ImportPreviewDto,
  ImportRequestDto,
  ImportResultDto,
  RebuildPreviewDto,
  RebuildResultDto,
  VersionIntegrityDto,
  WebhookTestDto,
} from './contracts-ops';
import { useLiveStore } from './live-store';
import { TERMINAL_RESTORE, useRestoreLive } from './restore-live';
import { isAppVisible, subscribeAppVisibility } from './visibility';
import { useServerHealth } from './server-health';
import type { MockBackendOptions } from './mock';
import { createTauriBackend, isTauri } from './tauri';

export type Unsubscribe = () => void;

/**
 * What a backend supports. The UI disables (with a "Próximamente" tooltip) what
 * the real backend does not support yet instead of showing made-up data.
 */
export interface BackendCapabilities {
  /** "Mostrar en Finder" (`revealInFinder`). */
  revealInFinder: boolean;
  /**
   * `TestAccess` can test an access as typed in the form (before saving). The
   * real backend only tests accesses of a registered server: the editor offers
   * "Guardar y probar" instead.
   */
  testUnsavedAccess: boolean;
  /** Settings → notifications. */
  notifications: boolean;
  /** Settings → per-server concurrency overrides. */
  serverConcurrencyOverrides: boolean;
  /** Settings → days the detailed run logs are kept. */
  runLogRetention: boolean;
}

/** The data explorer of a dump (SDD §14.13): `contracts-explorer.ts`, hooks in `ipc-explorer.ts`. */
export interface Backend
  extends ExplorerBackend, ContainersBackend, TerminalBackend, GitBackend, DatabasesBackend, FilesBackend, AlertsBackend, TrayBackend, UpdatesBackend, DestinationsBackend, DailyBackend, UiPrefsBackend, DrillBackend, StatsBackend, BandwidthBackend {
  /** What this backend supports. */
  readonly capabilities: BackendCapabilities;
  /** `GetSchematic` — the read model behind the main screen. */
  getSchematic(): Promise<SchematicDto>;
  /** `GetPlanDetail` — side panel: resource, retention, versions and breakdown. */
  getPlanDetail(planId: string): Promise<PlanDetailDto>;
  /** `RunPlanNow` (manual trigger). Resolves with the new run id. */
  runPlanNow(planId: string): Promise<string>;
  /** `CancelRun`. */
  cancelRun(runId: string): Promise<void>;
  /** `EnablePlan` / `DisablePlan`. */
  setPlanEnabled(planId: string, enabled: boolean): Promise<void>;
  /** `PinVersion` / `UnpinVersion`. */
  pinVersion(versionId: string, pinned: boolean): Promise<void>;
  /** `DeleteVersion`: deletes the file; the entry stays in the log as `deleted`. */
  deleteVersion(versionId: string): Promise<void>;
  /** Selects the file of a version in the Finder (`capabilities.revealInFinder`). */
  revealInFinder(versionId: string): Promise<void>;

  // --- Tasks ---------------------------------------------------------------
  /** `ListPlans` — every task with its definition and projected state. */
  listPlans(): Promise<PlanDto[]>;
  /** `CreatePlan`. Resolves with the new plan id. */
  createPlan(input: PlanInputDto): Promise<string>;
  /** `UpdatePlan` (server and source never change). */
  updatePlan(planId: string, input: PlanUpdateDto): Promise<void>;
  /** `ChangeRetention`. */
  changeRetention(planId: string, policy: RetentionPolicyDto): Promise<void>;
  /** `DuplicatePlan` — the copy starts paused. Resolves with its id. */
  duplicatePlan(planId: string): Promise<string>;
  /** `DeletePlan` — its versions stay in the repository and in the log. */
  deletePlan(planId: string): Promise<void>;

  // --- Servers -------------------------------------------------------------
  /** `ListServers`. */
  listServers(): Promise<ServerDto[]>;
  /** `GetServer`. */
  getServer(serverId: string): Promise<ServerDto>;
  /** `RegisterServer`. Resolves with the new server id. */
  registerServer(input: ServerInputDto): Promise<string>;
  /** `UpdateServer` (+ `AddAccess` / `RemoveAccess`). */
  updateServer(serverId: string, input: ServerInputDto): Promise<void>;
  /** `RemoveServer` — fails with `server_has_plans` while it has tasks. */
  removeServer(serverId: string): Promise<void>;
  /** `TestAccess` — version, latency and (SFTP) the host key for TOFU. */
  testAccess(input: TestAccessInputDto): Promise<AccessTestResultDto>;
  /** `TrustHostKey` — accept an SSH host key (trust on first use). */
  trustHostKey(input: TrustHostKeyInputDto): Promise<void>;
  /** `BrowseSource` — live: databases → tables, or a remote directory. */
  browseSource(req: BrowseRequestDto): Promise<BrowseResultDto>;
  /** `PreviewFileSelection` (proposed) — files and bytes a set of globs selects. */
  previewFileSelection(req: FileSelectionRequestDto): Promise<FileSelectionPreviewDto>;

  // --- Server groups (SDD §6.10) -------------------------------------------
  /** `ListServerGroups` — by position, with counts, state and space. */
  listServerGroups(): Promise<ServerGroupDto[]>;
  /** `CreateServerGroup` (at the end). Resolves with the new group id. */
  createServerGroup(name: string, color?: IdentityColor): Promise<string>;
  /** `RenameServerGroup` — fails with `name_taken`. */
  renameServerGroup(groupId: string, name: string): Promise<void>;
  /** `SetServerGroupAppearance` — colour and icon (recolouring is one case of it). */
  setServerGroupAppearance(groupId: string, appearance: AppearanceDto): Promise<void>;
  /** `ReorderServerGroups` — every group id, in the new order. */
  reorderServerGroups(groupIds: string[]): Promise<void>;
  /** `DeleteServerGroup` — its servers go to "Sin grupo". */
  deleteServerGroup(groupId: string): Promise<void>;
  /** `MoveServerToGroup` (`null` = "Sin grupo"). */
  moveServerToGroup(serverId: string, groupId: string | null): Promise<void>;
  /** `RunServerGroupNow` — "Copiar todo ahora". */
  runServerGroupNow(groupId: string): Promise<GroupRunResultDto>;
  /** `EnableServerGroupPlans` / `DisableServerGroupPlans`. */
  setServerGroupPlansEnabled(groupId: string, enabled: boolean): Promise<void>;

  // --- Appearance (SDD §6.10.1) --------------------------------------------
  /** `SetServerAppearance` — absent fields inherit (group colour or accent, default icon). */
  setServerAppearance(serverId: string, appearance: AppearanceDto): Promise<void>;
  /**
   * `UploadImage` — PNG, JPEG, WebP or GIF of 5 MB at most (never SVG). The backend
   * normalises it to a 256 × 256 PNG; identical images share the id.
   */
  uploadImage(bytes: Uint8Array): Promise<UploadedImageDto>;
  /** URL of an uploaded image (`arka-image://…` in the app, a `data:` URL in the mock). */
  imageUrl(imageId: string): string;

  // --- Previews (pure) -----------------------------------------------------
  /** `PreviewSchedule` — next 5 fires (ISO). Empty when the schedule is invalid or manual. */
  previewSchedule(schedule: ScheduleDto): Promise<string[]>;
  /** `PreviewRetention` — 90-day simulation and, editing, today's impact. */
  previewRetention(req: RetentionPreviewRequestDto): Promise<RetentionPreviewDto>;

  // --- Registro ------------------------------------------------------------
  /** `ListVersions(filter, page)` — newest first, deleted included. */
  listVersions(filter: VersionFilterDto, page: PageRequestDto): Promise<PageDto<VersionDto>>;
  /** `ListActivity(filter, page)` — newest first, keyset by cursor (no offset). */
  listActivity(filter: ActivityFilterDto, cursor: ActivityCursorDto | null, limit: number): Promise<ActivityPageDto>;
  /** `ListRunOutcomes` (proposed) — finished runs since `from` (heatmap). */
  listRunOutcomes(filter: RunOutcomeFilterDto): Promise<RunOutcomeDto[]>;
  /** `GetRunDetail` — phases (Gantt) and detailed log. */
  getRunDetail(runId: string): Promise<RunDetailDto>;

  // --- Settings ------------------------------------------------------------
  /** `GetSettings`. */
  getSettings(): Promise<SettingsDto>;
  /** `UpdateSettings`. */
  updateSettings(patch: SettingsPatchDto): Promise<void>;
  /** `GetDiagnostics` (proposed). */
  getDiagnostics(): Promise<DiagnosticsDto>;

  /** `run://progress` — every active run, ≤ 10 Hz. */
  onRunProgress(listener: (progress: RunProgressDto[]) => void): Unsubscribe;
  /** `run://state` — on every run transition. */
  onRunState(listener: (event: RunStateEvent) => void): Unsubscribe;
  /** `server://health` — on every health change. */
  onServerHealth(listener: (event: ServerHealthEvent) => void): Unsubscribe;
  /** `repository://status` — on change and every 60 s. */
  onRepositoryStatus(listener: (event: RepositoryStatusEvent) => void): Unsubscribe;
  /** `readmodel://invalidated` — after every projection. */
  onReadModelInvalidated(listener: (event: ReadModelInvalidatedEvent) => void): Unsubscribe;

  // --- Restores (SDD §6.12, §14.9) ------------------------------------------
  /** `GetRestorePlan` — one lane per resource of the server, with the version picked at `at` (now when absent). */
  getRestorePlan(serverId: string, at?: string): Promise<RestorePlanDto>;
  /** `GetVersionContents` — the tables of a dump, or ONE folder of a files version (`dir` relative, "" = root). */
  getVersionContents(versionId: string, dir?: string): Promise<VersionContentsDto>;
  /** `PreviewRestore` — problems, conflicts and what would be written. */
  previewRestore(req: RestorePreviewRequestDto): Promise<RestorePreviewDto>;
  /** `StartRestore` — resolves with the restore id. */
  startRestore(req: StartRestoreDto): Promise<string>;
  /** `CancelRestore`. */
  cancelRestore(restoreId: string): Promise<void>;
  /** `ListRestores` — the history, newest first. */
  listRestores(filter: RestoreFilterDto, page: PageRequestDto): Promise<PageDto<RestoreSummaryDto>>;
  /** `GetRestoreDetail` — result per item, Gantt of phases, safety backup and log. */
  getRestoreDetail(restoreId: string): Promise<RestoreDetailDto>;
  /** `restore://progress` — every active item, ≤ 10 Hz. */
  onRestoreProgress(listener: (progress: RestoreProgressDto[]) => void): Unsubscribe;
  /** `restore://state` — every transition of a job or of one of its items. */
  onRestoreState(listener: (event: RestoreStateEvent) => void): Unsubscribe;

  // --- Version index (SDD §12.3) ----------------------------------------------------------
  /** `GetVersionReport` — summary, host, server, task, phases, tables, warnings, log and tree stats. */
  getVersionReport(versionId: string): Promise<VersionReportDto>;
  /** `ListVersionFiles` — ONE folder of the index (`dir` relative, "" = root). */
  listVersionFiles(versionId: string, dir?: string): Promise<VersionFilesDto>;
  /** `SearchFiles` — in which versions a file appears and with which fingerprint. */
  searchFiles(req: SearchFilesRequestDto): Promise<SearchFilesDto>;
  /** `CompareVersions` — added, removed and modified files and the tables that differ (`a` = older). */
  compareVersions(req: CompareRequestDto): Promise<VersionComparisonDto>;
  /** `ExportVersionReport` — the report as a self-contained HTML page. */
  exportVersionReport(versionId: string): Promise<ExportedReportDto>;

  // --- Operations (RF-21, RF-22, RF-25, SDD §9.5) ---------------------------------------
  /** `SetWebhook` — `null` removes it; the URL is kept in the keychain. */
  setWebhook(url: string | null): Promise<void>;
  /** `TestWebhook` — `null` tests the stored one. */
  testWebhook(url: string | null): Promise<WebhookTestDto>;
  /** `VerifyVersion` — recomputes the SHA-256 now. */
  verifyVersion(versionId: string): Promise<VersionIntegrityDto>;
  /** `StartVerification` — a pass over every version; `false` if one is already running. */
  startVerification(): Promise<boolean>;
  /** `PreviewRebuildCatalog` — what scanning the repository would change. */
  previewRebuildCatalog(): Promise<RebuildPreviewDto>;
  /** `RebuildCatalog` — applies it in one transaction. */
  rebuildCatalog(): Promise<RebuildResultDto>;
  /** `ExportConfig` — the backend asks where to save it. */
  exportConfig(req: ExportConfigRequestDto): Promise<ExportConfigResultDto>;
  /** `PreviewImport` — new, existing and invalid items of an XML. */
  previewImport(xml: string, password: string | null): Promise<ImportPreviewDto>;
  /** `ImportConfig` — all or nothing; imported tasks start paused. */
  importConfig(req: ImportRequestDto): Promise<ImportResultDto>;
  /** `app://notification` — a system notification was shown. */
  onAppNotification(listener: (event: AppNotificationPayload) => void): Unsubscribe;
  /** `app://navigate` — the user clicked a system notification. */
  onAppNavigate(listener: (event: AppNavigatePayload) => void): Unsubscribe;
}

export type BackendKind = 'mock' | 'tauri';

/**
 * `VITE_BACKEND` forces a backend; otherwise the real one inside the Tauri
 * webview (it injects `__TAURI_INTERNALS__`) and the mock in a plain browser.
 */
export function selectBackendKind(forced: string | undefined, inTauri: boolean): BackendKind {
  if (forced === 'mock' || forced === 'tauri') return forced;
  return inTauri ? 'tauri' : 'mock';
}

function selectedBackendKind(): BackendKind {
  return selectBackendKind(import.meta.env.VITE_BACKEND, isTauri());
}

/**
 * The backend is chosen once, before the app renders. The simulated backend is a large
 * development-only chunk: it is imported dynamically and only in mock mode, so a Tauri
 * build never downloads it (top-level await keeps `getBackend()` synchronous for callers).
 */
const backendKind = selectedBackendKind();
let createMock: ((options: MockBackendOptions) => Backend) | null = null;
if (backendKind === 'mock') {
  const mock = await import('./mock');
  createMock = mock.createMockBackend;
}

let instance: Backend | null = null;

export function getBackend(): Backend {
  if (!instance) {
    if (backendKind === 'tauri') {
      instance = createTauriBackend();
    } else if (createMock) {
      instance = createMock(mockOptionsFromUrl());
    } else {
      throw new Error('mock backend requested but its module was not loaded');
    }
  }
  return instance;
}

/** Test seam: replace the backend (vitest, storybook-like harnesses). */
export function setBackend(backend: Backend | null): void {
  instance = backend;
}

function mockOptionsFromUrl() {
  if (typeof window === 'undefined') return {};
  const params = new URLSearchParams(window.location.search);
  return {
    stress: params.get('stress') === '1',
    empty: params.get('empty') === '1',
    showcase: params.get('showcase') === '1',
    loginItemBlocked: params.get('loginItem') === 'blocked',
    calm: params.get('calm') === '1',
    paused: params.get('paused') === '1',
    update: params.get('update') === '1' ? ('available' as const) : params.get('update') === 'error' ? ('error' as const) : ('none' as const),
    localServer: params.get('localServer') === '1',
    newSources: params.get('newSources') === '1',
    battery: params.get('battery') === '1',
    recovery: params.get('recovery') === '1',
    seed: params.has('seed') ? Number(params.get('seed')) : undefined,
  };
}

// ---------------------------------------------------------------------------
// Query keys (must match the keys the backend sends in readmodel://invalidated)
// ---------------------------------------------------------------------------

export const queryKeys = {
  schematic: ['schematic'] as const,
  plan: (planId: string) => ['plan', planId] as const,
  plans: ['plans'] as const,
  servers: ['servers'] as const,
  server: (serverId: string) => ['servers', serverId] as const,
  serverGroups: ['serverGroups'] as const,
  versions: (filter: VersionFilterDto) => ['versions', filter] as const,
  activity: (filter: ActivityFilterDto) => ['activity', filter] as const,
  runOutcomes: (filter: RunOutcomeFilterDto) => ['runOutcomes', filter] as const,
  run: (runId: string) => ['run', runId] as const,
  settings: ['settings'] as const,
  diagnostics: ['diagnostics'] as const,
  browse: (req: BrowseRequestDto) => ['browse', req] as const,
  fileSelection: (req: FileSelectionRequestDto) => ['fileSelection', req] as const,
  previewSchedule: (schedule: ScheduleDto) => ['previewSchedule', schedule] as const,
  previewRetention: (req: RetentionPreviewRequestDto) => ['previewRetention', req] as const,
  /** Restores: the backend invalidates `['restores']` and `['restore', id]`. */
  restores: (filter: RestoreFilterDto) => ['restores', filter] as const,
  restore: (restoreId: string) => ['restore', restoreId] as const,
  restorePlan: (serverId: string) => ['restorePlan', serverId] as const,
  versionContents: (versionId: string, dir: string) => ['versionContents', versionId, dir] as const,
  restorePreview: (req: RestorePreviewRequestDto) => ['restorePreview', req] as const,
  /** Version index: immutable per version (the report follows the version's status). */
  versionReport: (versionId: string) => ['versionReport', versionId] as const,
  versionFiles: (versionId: string, dir: string) => ['versionFiles', versionId, dir] as const,
  searchFiles: (req: SearchFilesRequestDto) => ['searchFiles', req] as const,
  compareVersions: (req: CompareRequestDto) => ['compareVersions', req] as const,
};

/** Page size of the virtualized logs. */
export const LOG_PAGE = 200;

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

export function useSchematic() {
  return useQuery({
    queryKey: queryKeys.schematic,
    queryFn: () => getBackend().getSchematic(),
    staleTime: Infinity,
  });
}

export function usePlanDetail(planId: string | null) {
  return useQuery({
    queryKey: queryKeys.plan(planId ?? ''),
    queryFn: () => getBackend().getPlanDetail(planId ?? ''),
    enabled: planId !== null,
    staleTime: Infinity,
  });
}

export function usePlans() {
  return useQuery({ queryKey: queryKeys.plans, queryFn: () => getBackend().listPlans(), staleTime: Infinity });
}

export function useServers() {
  return useQuery({ queryKey: queryKeys.servers, queryFn: () => getBackend().listServers(), staleTime: Infinity });
}

export function useServerGroups() {
  return useQuery({ queryKey: queryKeys.serverGroups, queryFn: () => getBackend().listServerGroups(), staleTime: Infinity });
}

export function useServer(serverId: string | null) {
  return useQuery({
    queryKey: queryKeys.server(serverId ?? ''),
    queryFn: () => getBackend().getServer(serverId ?? ''),
    enabled: serverId !== null,
    staleTime: Infinity,
  });
}

/** Infinite, newest-first pages of the copies log. */
export function useVersions(filter: VersionFilterDto) {
  return useInfiniteQuery({
    queryKey: queryKeys.versions(filter),
    queryFn: ({ pageParam }) => getBackend().listVersions(filter, { offset: pageParam, limit: LOG_PAGE }),
    initialPageParam: 0,
    getNextPageParam: (last) => (last.offset + last.items.length < last.total ? last.offset + last.items.length : undefined),
    placeholderData: keepPreviousData,
    staleTime: Infinity,
  });
}

/** Infinite, newest-first pages of the activity journal (keyset by `(ts, id)`). */
export function useActivity(filter: ActivityFilterDto) {
  return useInfiniteQuery({
    queryKey: queryKeys.activity(filter),
    queryFn: ({ pageParam }) => getBackend().listActivity(filter, pageParam, LOG_PAGE),
    initialPageParam: null as ActivityCursorDto | null,
    getNextPageParam: (last) => (last.hasMore ? last.nextCursor : undefined),
    placeholderData: keepPreviousData,
    staleTime: Infinity,
  });
}

export function useRunOutcomes(filter: RunOutcomeFilterDto) {
  return useQuery({
    queryKey: queryKeys.runOutcomes(filter),
    queryFn: () => getBackend().listRunOutcomes(filter),
    placeholderData: keepPreviousData,
    staleTime: Infinity,
  });
}

export function useRunDetail(runId: string | null) {
  return useQuery({
    queryKey: queryKeys.run(runId ?? ''),
    queryFn: () => getBackend().getRunDetail(runId ?? ''),
    enabled: runId !== null,
    staleTime: Infinity,
  });
}

export function useSettings() {
  return useQuery({ queryKey: queryKeys.settings, queryFn: () => getBackend().getSettings(), staleTime: Infinity });
}

/** What the current backend supports (constant for the life of the app). */
export function useCapabilities(): BackendCapabilities {
  return getBackend().capabilities;
}

export function useDiagnostics() {
  return useQuery({ queryKey: queryKeys.diagnostics, queryFn: () => getBackend().getDiagnostics(), staleTime: 10_000 });
}

export function useBrowseSource(req: BrowseRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.browse(req ?? { serverId: '', access: 'local' }),
    queryFn: () => getBackend().browseSource(req ?? { serverId: '', access: 'local' }),
    enabled: req !== null,
    staleTime: 60_000,
    retry: false,
  });
}

export function useFileSelectionPreview(req: FileSelectionRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.fileSelection(req ?? { serverId: '', access: 'local', root: '', include: [], exclude: [] }),
    queryFn: () => getBackend().previewFileSelection(req ?? { serverId: '', access: 'local', root: '', include: [], exclude: [] }),
    enabled: req !== null,
    placeholderData: keepPreviousData,
    staleTime: 60_000,
  });
}

export function useSchedulePreview(schedule: ScheduleDto | null) {
  return useQuery({
    queryKey: queryKeys.previewSchedule(schedule ?? { kind: 'manual' }),
    queryFn: () => getBackend().previewSchedule(schedule ?? { kind: 'manual' }),
    enabled: schedule !== null,
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });
}

export function useRetentionPreview(req: RetentionPreviewRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.previewRetention(req ?? { policy: { minKeep: 1 }, schedule: { kind: 'manual' } }),
    queryFn: () => getBackend().previewRetention(req ?? { policy: { minKeep: 1 }, schedule: { kind: 'manual' } }),
    enabled: req !== null,
    placeholderData: keepPreviousData,
    staleTime: 60_000,
  });
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

export function useRunPlanNow() {
  return useMutation({ mutationFn: (planId: string) => getBackend().runPlanNow(planId) });
}

export function useCancelRun() {
  return useMutation({ mutationFn: (runId: string) => getBackend().cancelRun(runId) });
}

export function useSetPlanEnabled() {
  return useMutation({
    mutationFn: ({ planId, enabled }: { planId: string; enabled: boolean }) =>
      getBackend().setPlanEnabled(planId, enabled),
  });
}

export function usePinVersion() {
  return useMutation({
    mutationFn: ({ versionId, pinned }: { versionId: string; pinned: boolean }) =>
      getBackend().pinVersion(versionId, pinned),
  });
}

export function useRevealInFinder() {
  return useMutation({ mutationFn: (versionId: string) => getBackend().revealInFinder(versionId) });
}

export function useDeleteVersion() {
  return useMutation({ mutationFn: (versionId: string) => getBackend().deleteVersion(versionId) });
}

export function useCreatePlan() {
  return useMutation({ mutationFn: (input: PlanInputDto) => getBackend().createPlan(input) });
}

export function useUpdatePlan() {
  return useMutation({
    mutationFn: ({ planId, input }: { planId: string; input: PlanUpdateDto }) => getBackend().updatePlan(planId, input),
  });
}

export function useChangeRetention() {
  return useMutation({
    mutationFn: ({ planId, policy }: { planId: string; policy: RetentionPolicyDto }) => getBackend().changeRetention(planId, policy),
  });
}

export function useDuplicatePlan() {
  return useMutation({ mutationFn: (planId: string) => getBackend().duplicatePlan(planId) });
}

export function useDeletePlan() {
  return useMutation({ mutationFn: (planId: string) => getBackend().deletePlan(planId) });
}

export function useRegisterServer() {
  return useMutation({ mutationFn: (input: ServerInputDto) => getBackend().registerServer(input) });
}

export function useUpdateServer() {
  return useMutation({
    mutationFn: ({ serverId, input }: { serverId: string; input: ServerInputDto }) => getBackend().updateServer(serverId, input),
  });
}

export function useRemoveServer() {
  return useMutation({ mutationFn: (serverId: string) => getBackend().removeServer(serverId) });
}

export function useTestAccess() {
  return useMutation({ mutationFn: (input: TestAccessInputDto) => getBackend().testAccess(input) });
}

export function useTrustHostKey() {
  return useMutation({ mutationFn: (input: TrustHostKeyInputDto) => getBackend().trustHostKey(input) });
}

export function useCreateServerGroup() {
  return useMutation({ mutationFn: ({ name, color }: { name: string; color?: IdentityColor }) => getBackend().createServerGroup(name, color) });
}

export function useRenameServerGroup() {
  return useMutation({ mutationFn: ({ groupId, name }: { groupId: string; name: string }) => getBackend().renameServerGroup(groupId, name) });
}

export function useSetServerGroupAppearance() {
  return useMutation({
    mutationFn: ({ groupId, appearance }: { groupId: string; appearance: AppearanceDto }) =>
      getBackend().setServerGroupAppearance(groupId, appearance),
  });
}

export function useSetServerAppearance() {
  return useMutation({
    mutationFn: ({ serverId, appearance }: { serverId: string; appearance: AppearanceDto }) =>
      getBackend().setServerAppearance(serverId, appearance),
  });
}

export function useUploadImage() {
  return useMutation({ mutationFn: (bytes: Uint8Array) => getBackend().uploadImage(bytes) });
}

/** URL of an uploaded image (stable per id: the webview caches it). */
export function imageUrl(imageId: string): string {
  return getBackend().imageUrl(imageId);
}

/** Reorders optimistically: the containers move at once and roll back on failure. */
export function useReorderServerGroups() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (groupIds: string[]) => getBackend().reorderServerGroups(groupIds),
    onMutate: (groupIds) => {
      const reorder = <T extends { id: string; position: number }>(list: T[] | undefined): T[] | undefined =>
        list
          ?.map((g) => ({ ...g, position: Math.max(0, groupIds.indexOf(g.id)) }))
          .sort((a, b) => a.position - b.position);
      const groups = queryClient.getQueryData<ServerGroupDto[]>(queryKeys.serverGroups);
      const schematic = queryClient.getQueryData<SchematicDto>(queryKeys.schematic);
      queryClient.setQueryData<ServerGroupDto[]>(queryKeys.serverGroups, (prev) => reorder(prev));
      queryClient.setQueryData<SchematicDto>(queryKeys.schematic, (prev) => (prev ? { ...prev, groups: reorder(prev.groups) ?? [] } : prev));
      return { groups, schematic };
    },
    onError: (_error, _ids, previous) => {
      if (previous?.groups) queryClient.setQueryData(queryKeys.serverGroups, previous.groups);
      if (previous?.schematic) queryClient.setQueryData(queryKeys.schematic, previous.schematic);
    },
  });
}

export function useDeleteServerGroup() {
  return useMutation({ mutationFn: (groupId: string) => getBackend().deleteServerGroup(groupId) });
}

/** Moves optimistically (the dragged card lands at once); the read models confirm it. */
export function useMoveServerToGroup() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ serverId, groupId }: { serverId: string; groupId: string | null }) =>
      getBackend().moveServerToGroup(serverId, groupId),
    onMutate: ({ serverId, groupId }) => {
      const move = <T extends { id: string; groupId?: string }>(s: T): T => {
        if (s.id !== serverId) return s;
        const next = { ...s };
        if (groupId) next.groupId = groupId;
        else delete next.groupId;
        return next;
      };
      const servers = queryClient.getQueryData<ServerDto[]>(queryKeys.servers);
      const schematic = queryClient.getQueryData<SchematicDto>(queryKeys.schematic);
      queryClient.setQueryData<ServerDto[]>(queryKeys.servers, (prev) => prev?.map(move));
      queryClient.setQueryData<SchematicDto>(queryKeys.schematic, (prev) => (prev ? { ...prev, servers: prev.servers.map(move) } : prev));
      return { servers, schematic };
    },
    onError: (_error, _vars, previous) => {
      if (previous?.servers) queryClient.setQueryData(queryKeys.servers, previous.servers);
      if (previous?.schematic) queryClient.setQueryData(queryKeys.schematic, previous.schematic);
    },
  });
}

export function useRunServerGroupNow() {
  return useMutation({ mutationFn: (groupId: string) => getBackend().runServerGroupNow(groupId) });
}

export function useSetServerGroupPlansEnabled() {
  return useMutation({
    mutationFn: ({ groupId, enabled }: { groupId: string; enabled: boolean }) => getBackend().setServerGroupPlansEnabled(groupId, enabled),
  });
}

export function useUpdateSettings() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (patch: SettingsPatchDto) => getBackend().updateSettings(patch),
    // Settings are not a domain event: the real backend sends no `readmodel://invalidated` for them.
    onSettled: () => Promise.all([
      queryClient.invalidateQueries({ queryKey: queryKeys.settings }),
      queryClient.invalidateQueries({ queryKey: queryKeys.diagnostics }),
    ]),
  });
}

// ---------------------------------------------------------------------------
// Events → zustand + react-query (mount once, at the root)
// ---------------------------------------------------------------------------

const TERMINAL_RUN_STATES: ReadonlySet<RunStateEvent['state']> = new Set(['succeeded', 'failed', 'cancelled', 'skipped']);

/**
 * Refetches only the mounted (active) queries of each key. The backend coalesces bursts;
 * with `cancelRefetch: false`, invalidating a key that is already fetching does not throw
 * away the request in flight (SDD §9.4), so an invalidated hidden query never refetches.
 *
 * react-query would answer such an invalidation with the promise in flight and then mark the
 * query fresh with data read BEFORE the change: the invalidation would be lost. So a query that
 * is fetching when it is invalidated is invalidated again as soon as that fetch ends.
 */
export function invalidateReadModels(client: QueryClient, keys: readonly (readonly string[])[]): void {
  for (const key of keys) {
    for (const query of client.getQueryCache().findAll({ queryKey: key, type: 'active' })) {
      if (query.state.fetchStatus === 'fetching') reinvalidateAfterFetch(client, query);
    }
    // `cancelRefetch` is the second argument of v5's `invalidateQueries`, not a filter.
    void client.invalidateQueries({ queryKey: key, refetchType: 'active' }, { cancelRefetch: false });
  }
}

type CachedQuery = ReturnType<ReturnType<QueryClient['getQueryCache']>['findAll']>[number];

/** Queries already waiting for their fetch to end before being invalidated again. */
const awaitingReinvalidation = new WeakSet<CachedQuery>();

function reinvalidateAfterFetch(client: QueryClient, query: CachedQuery): void {
  if (awaitingReinvalidation.has(query)) return;
  awaitingReinvalidation.add(query);
  const cache = client.getQueryCache();
  const unsubscribe = cache.subscribe((event) => {
    if (event.query !== query) return;
    if (event.type === 'removed') {
      unsubscribe();
      awaitingReinvalidation.delete(query);
      return;
    }
    if (query.state.fetchStatus === 'fetching') return;
    unsubscribe();
    awaitingReinvalidation.delete(query);
    void client.invalidateQueries(
      { queryKey: query.queryKey, exact: true, refetchType: 'active' },
      { cancelRefetch: false },
    );
  });
}

export function useBackendEvents(): void {
  const queryClient = useQueryClient();

  useEffect(() => {
    const backend = getBackend();
    const live = useLiveStore.getState();
    // A hidden window keeps the latest sample and applies it when it is shown: no renders
    // (and no particle work) in the background, and nothing stale on return.
    let hiddenRun: RunProgressDto[] | null = null;
    let hiddenRestore: RestoreProgressDto[] | null = null;

    const offs = [
      backend.onRunProgress((progress) => {
        if (isAppVisible()) live.applyProgress(progress);
        else hiddenRun = progress;
      }),
      backend.onRunState((event) => {
        live.applyRunState(event);
        // The backend invalidates neither the heatmap outcomes nor the run detail.
        if (TERMINAL_RUN_STATES.has(event.state)) {
          void queryClient.invalidateQueries({ queryKey: ['runOutcomes'] });
          void queryClient.invalidateQueries({ queryKey: queryKeys.run(event.runId) });
        }
      }),
      backend.onServerHealth((event) => {
        // The schematic reads the live values from this store; its query cache is untouched,
        // so a probe never rebuilds the graph. The Servers screen reads the read model: update
        // it only when a value really changed (a probe with the same health is a no-op).
        useServerHealth.getState().apply({
          serverId: event.serverId,
          health: event.health,
          ...(event.latencyMs !== undefined ? { latencyMs: event.latencyMs } : {}),
          ...(event.offlineSince !== undefined ? { offlineSince: event.offlineSince } : {}),
        });
        queryClient.setQueryData<ServerDto[]>(queryKeys.servers, (prev) => {
          const index = prev?.findIndex((s) => s.id === event.serverId) ?? -1;
          if (!prev || index < 0) return prev;
          const current = prev[index];
          if (!current) return prev;
          if (current.health === event.health && current.latencyMs === event.latencyMs && current.offlineSince === event.offlineSince) return prev;
          const updated: ServerDto = { ...current, health: event.health, lastCheckedAt: new Date().toISOString() };
          if (event.latencyMs !== undefined) updated.latencyMs = event.latencyMs;
          else delete updated.latencyMs;
          if (event.offlineSince !== undefined) updated.offlineSince = event.offlineSince;
          else delete updated.offlineSince;
          const next = prev.slice();
          next[index] = updated;
          return next;
        });
      }),
      backend.onRepositoryStatus((event) => {
        queryClient.setQueryData<SchematicDto>(queryKeys.schematic, (prev) =>
          prev
            ? {
                ...prev,
                localNode: {
                  ...prev.localNode,
                  mounted: event.mounted,
                  freeBytes: event.freeBytes,
                  usedByArkaBytes: event.usedByArkaBytes,
                },
              }
            : prev,
        );
      }),
      backend.onReadModelInvalidated((event) => invalidateReadModels(queryClient, event.keys)),
      backend.onUpdateStatus((status) => queryClient.setQueryData(['updates'], status)),
      backend.onRestoreProgress((progress) => {
        if (isAppVisible()) useRestoreLive.getState().applyProgress(progress);
        else hiddenRestore = progress;
      }),
      backend.onRestoreState((event) => {
        useRestoreLive.getState().applyState(event);
        // Phase changes are not projected: the open detail (Gantt) refetches on its own.
        void queryClient.invalidateQueries({ queryKey: queryKeys.restore(event.restoreId) });
        if (TERMINAL_RESTORE.has(event.state)) {
          void queryClient.invalidateQueries({ queryKey: ['restores'] });
          // New pinned versions ("antes de restaurar") and the restored resources.
          void queryClient.invalidateQueries({ queryKey: ['restorePlan'] });
        }
      }),
    ];
    const offVisibility = subscribeAppVisibility((visibleNow) => {
      if (!visibleNow) return;
      if (hiddenRun) {
        useLiveStore.getState().applyProgress(hiddenRun);
        hiddenRun = null;
      }
      if (hiddenRestore) {
        useRestoreLive.getState().applyProgress(hiddenRestore);
        hiddenRestore = null;
      }
    });
    return () => {
      offs.forEach((off) => off());
      offVisibility();
    };
  }, [queryClient]);
}

// ---------------------------------------------------------------------------
// Restores (SDD §6.12, §14.9)
// ---------------------------------------------------------------------------

/** The lanes of a server (step "Cuándo"); the cursor is resolved on the client. */
export function useRestorePlan(serverId: string | null) {
  return useQuery({
    queryKey: queryKeys.restorePlan(serverId ?? ''),
    queryFn: () => getBackend().getRestorePlan(serverId ?? ''),
    enabled: serverId !== null,
    staleTime: 30_000,
  });
}

/** Tables of a dump, or one folder of a files version (lazy tree). */
export function useVersionContents(versionId: string | null, dir = '') {
  return useQuery({
    queryKey: queryKeys.versionContents(versionId ?? '', dir),
    queryFn: () => getBackend().getVersionContents(versionId ?? '', dir),
    enabled: versionId !== null,
    staleTime: Infinity,
  });
}

/** Live validation of the wizard (problems, conflicts, writes). */
export function useRestorePreview(req: RestorePreviewRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.restorePreview(req ?? { items: [], safetyBackup: false }),
    queryFn: () => getBackend().previewRestore(req ?? { items: [], safetyBackup: false }),
    enabled: req !== null && req.items.length > 0,
    placeholderData: keepPreviousData,
    staleTime: 15_000,
    retry: false,
  });
}

export function useRestores(filter: RestoreFilterDto) {
  return useInfiniteQuery({
    queryKey: queryKeys.restores(filter),
    queryFn: ({ pageParam }) => getBackend().listRestores(filter, { offset: pageParam, limit: 50 }),
    initialPageParam: 0,
    getNextPageParam: (last) => (last.offset + last.items.length < last.total ? last.offset + last.items.length : undefined),
    placeholderData: keepPreviousData,
    staleTime: Infinity,
  });
}

export function useRestoreDetail(restoreId: string | null) {
  return useQuery({
    queryKey: queryKeys.restore(restoreId ?? ''),
    queryFn: () => getBackend().getRestoreDetail(restoreId ?? ''),
    enabled: restoreId !== null,
    staleTime: Infinity,
  });
}

export function useStartRestore() {
  return useMutation({ mutationFn: (req: StartRestoreDto) => getBackend().startRestore(req) });
}

export function useCancelRestore() {
  return useMutation({
    mutationFn: (restoreId: string) => getBackend().cancelRestore(restoreId),
    onMutate: (restoreId) => useRestoreLive.getState().markCancelling(restoreId),
  });
}

// ---------------------------------------------------------------------------
// Version index (SDD §12.3): report, file tree, search, comparison, export
// ---------------------------------------------------------------------------

/** The report of a version (`hasIndex = false` for versions from before the index). */
export function useVersionReport(versionId: string | null) {
  return useQuery({
    queryKey: queryKeys.versionReport(versionId ?? ''),
    queryFn: () => getBackend().getVersionReport(versionId ?? ''),
    enabled: versionId !== null,
    staleTime: 60_000,
  });
}

/** One folder of the index of a version (lazy tree: one query per opened folder). */
export function useVersionFiles(versionId: string | null, dir = '') {
  return useQuery({
    queryKey: queryKeys.versionFiles(versionId ?? '', dir),
    queryFn: () => getBackend().listVersionFiles(versionId ?? '', dir),
    enabled: versionId !== null,
    staleTime: Infinity,
  });
}

/** A file in every version (`null` = no search yet). */
export function useSearchFiles(req: SearchFilesRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.searchFiles(req ?? {}),
    queryFn: () => getBackend().searchFiles(req ?? {}),
    enabled: req !== null,
    placeholderData: keepPreviousData,
    staleTime: 30_000,
    retry: false,
  });
}

/** Two versions side by side (`null` = nothing picked yet). */
export function useCompareVersions(req: CompareRequestDto | null) {
  return useQuery({
    queryKey: queryKeys.compareVersions(req ?? { a: '', b: '', page: { offset: 0, limit: 0 } }),
    queryFn: () => getBackend().compareVersions(req ?? { a: '', b: '', page: { offset: 0, limit: 0 } }),
    enabled: req !== null,
    placeholderData: keepPreviousData,
    staleTime: 60_000,
    retry: false,
  });
}

/** "Exportar HTML": the page comes back as text; the screen downloads it. */
export function useExportVersionReport() {
  return useMutation({ mutationFn: (versionId: string) => getBackend().exportVersionReport(versionId) });
}
