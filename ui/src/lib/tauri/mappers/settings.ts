/**
 * Ajustes: `SettingsDto` + login item (`getLaunchAtLogin`) + default paths
 * (`AppInfoDto`) → the `SettingsDto` of the UI, and a patch → `UpdateSettings`
 * + `setLaunchAtLogin`. The webhook goes through its own command (`SetWebhook`)
 * and the verification status is read-only: neither travels in `UpdateSettings`.
 */
import type { AppInfoDto, DiagnosticsDto as BDiagnosticsDto, SettingsDto as BSettingsDto, UpdateSettings } from '@/bindings';
import type { DiagnosticsDto, DockIcon, SettingsDto, SettingsPatchDto } from '@/lib/contracts';
import type { LowSpacePolicyDto } from '@/lib/contracts-alerts';
import type { NotificationPrefsDto, NotificationSettingsDto, VerificationScheduleDto, VerificationStatusDto } from '@/lib/contracts-ops';

/** The operations fields (SDD §10.8) of the backend settings (absent with an older backend). */
type BOpsSettings = Partial<{
  serverConcurrency: Partial<Record<string, number>>;
  runLogRetentionDays: number;
  notifications: NotificationSettingsDto;
  verification: VerificationStatusDto;
  space: LowSpacePolicyDto;
  // Background (SDD §14.15).
  dockIcon: DockIcon;
  openWindowAtLogin: boolean;
}>;

/** The operations fields of `UpdateSettings`. */
type BOpsUpdate = Partial<{
  serverConcurrency: Partial<Record<string, number>> | null;
  runLogRetentionDays: number | null;
  notifications: NotificationPrefsDto | null;
  verification: VerificationScheduleDto | null;
  space: LowSpacePolicyDto | null;
  dockIcon: DockIcon | null;
  openWindowAtLogin: boolean | null;
}>;

/** The login item as read from the plugin: its state, or why it could not be read. */
export type LoginItemRead = { ok: true; enabled: boolean } | { ok: false; error: string };

function limits(raw: Partial<Record<string, number>> | undefined): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [id, limit] of Object.entries(raw ?? {})) if (typeof limit === 'number') out[id] = limit;
  return out;
}

export function settingsFromBackend(
  s: Omit<BSettingsDto, keyof BOpsSettings> & BOpsSettings,
  login: boolean | LoginItemRead,
  app: Pick<AppInfoDto, 'defaultStagingDir'>,
): SettingsDto {
  const read: LoginItemRead = typeof login === 'boolean' ? { ok: true, enabled: login } : login;
  return {
    repositoryPath: s.repositoryRoot,
    stagingPath: s.stagingDir ?? app.defaultStagingDir,
    maxConcurrentRuns: s.maxConcurrentRuns,
    perServerConcurrency: s.maxRunsPerServer,
    serverConcurrency: limits(s.serverConcurrency),
    launchAtLogin: read.ok ? read.enabled : false,
    ...(read.ok ? {} : { launchAtLoginError: read.error }),
    ...(s.openWindowAtLogin !== undefined ? { openWindowAtLogin: s.openWindowAtLogin } : {}),
    ...(s.dockIcon !== undefined ? { dockIcon: s.dockIcon } : {}),
    ...(s.runLogRetentionDays !== undefined ? { runLogRetentionDays: s.runLogRetentionDays } : {}),
    ...(s.notifications ? { notifications: { ...s.notifications, webhook: s.notifications.webhook ?? null } } : {}),
    ...(s.verification ? { verification: { ...s.verification } } : {}),
    ...(s.space ? { space: { ...s.space } } : {}),
  };
}

export interface SettingsEdit {
  /** `null`: nothing for `UpdateSettings`. */
  update: (UpdateSettings & BOpsUpdate) | null;
  /** `undefined`: the login item does not change. */
  launchAtLogin: boolean | undefined;
  /** Fields of the patch the backend ignores. */
  unsupported: string[];
}

/** The default staging folder is sent as `''` (= keep following the default). */
export function settingsPatchToBackend(patch: SettingsPatchDto, app: Pick<AppInfoDto, 'defaultStagingDir'>): SettingsEdit {
  const update: UpdateSettings & BOpsUpdate = {};
  if (patch.repositoryPath !== undefined) update.repositoryRoot = patch.repositoryPath.trim();
  if (patch.stagingPath !== undefined) {
    const staging = patch.stagingPath.trim();
    update.stagingDir = staging === app.defaultStagingDir ? '' : staging;
  }
  if (patch.maxConcurrentRuns !== undefined) update.maxConcurrentRuns = patch.maxConcurrentRuns;
  if (patch.perServerConcurrency !== undefined) update.maxRunsPerServer = patch.perServerConcurrency;
  if (patch.serverConcurrency !== undefined) update.serverConcurrency = { ...patch.serverConcurrency };
  if (patch.runLogRetentionDays !== undefined) update.runLogRetentionDays = patch.runLogRetentionDays;
  if (patch.notifications !== undefined) {
    const { runFailed, restoreFailed, lowSpace, hostKeyChanged, verificationFailed, runSucceeded } = patch.notifications;
    update.notifications = { runFailed, restoreFailed, lowSpace, hostKeyChanged, verificationFailed, runSucceeded };
  }
  if (patch.verification !== undefined) {
    const { enabled, everyDays, windowStartHour, windowEndHour } = patch.verification;
    update.verification = { enabled, everyDays, windowStartHour, windowEndHour };
  }
  if (patch.space !== undefined) {
    const { lowPercent, lowBytes, criticalPercent, criticalBytes } = patch.space;
    update.space = { lowPercent, lowBytes, criticalPercent, criticalBytes };
  }
  if (patch.dockIcon !== undefined) update.dockIcon = patch.dockIcon;
  if (patch.openWindowAtLogin !== undefined) update.openWindowAtLogin = patch.openWindowAtLogin;
  return {
    update: Object.keys(update).length > 0 ? update : null,
    launchAtLogin: patch.launchAtLogin,
    unsupported: [],
  };
}

export function diagnosticsFromBackend(d: BDiagnosticsDto): DiagnosticsDto {
  return {
    appVersion: d.app.version,
    build: d.app.build,
    os: d.app.os,
    dataDir: d.app.dataDir,
    databasePath: d.app.databasePath,
    logsDir: d.app.logsDir,
    schedulerRunning: d.schedulerRunning,
    repositoryMounted: d.repositoryMounted,
    keychainAvailable: d.keychainAvailable,
    pendingOutbox: d.pendingOutbox,
    activeRuns: d.activeRuns,
    uptimeS: d.uptimeS,
  };
}
