/**
 * Arka in the background (SDD §14.15, §15): the quick panel of the menu bar (`GetTrayStatus`),
 * the pause of the scheduled copies (`PauseSchedule` / `ResumeSchedule`) and the window.
 * Hooks in `ipc-tray.ts`; the panel lives in `features/tray`.
 */
import type { IdentityDto } from './contracts';
import type { AlertDto, AlertSummaryDto } from './contracts-alerts';
import type { NotificationTargetDto } from './contracts-ops';

/** The scheduled copies are paused (`until` absent: until the user resumes). */
export interface SchedulePauseDto {
  since: string;
  until?: string;
}

/** The tasks, counted by the state of their line. */
export interface TrayPlansDto {
  total: number;
  enabled: number;
  /** Copying or restoring now. */
  busy: number;
  failed: number;
  warnings: number;
  offline: number;
}

/** A copy in progress (phase and progress come with `run://progress`). */
export interface TrayRunDto {
  runId: string;
  planId: string;
  planName: string;
  serverId: string;
  serverName: string;
  kind: 'database' | 'files';
  identity: IdentityDto;
}

/** A restore in progress (its items advance with `restore://progress`). */
export interface TrayRestoreDto {
  restoreId: string;
  serverNames: string[];
  items: number;
}

export interface TrayNextRunDto {
  planId: string;
  planName: string;
  serverName: string;
  at: string;
  identity: IdentityDto;
}

/** `GetTrayStatus`. */
export interface TrayStatusDto {
  plans: TrayPlansDto;
  runs: TrayRunDto[];
  restores: TrayRestoreDto[];
  alerts: AlertSummaryDto;
  /** The newest open alerts (3 at most). */
  latestAlerts: AlertDto[];
  /** The next scheduled copies (3 at most). */
  nextRuns: TrayNextRunDto[];
  pause?: SchedulePauseDto;
  /** The repository volume of this computer. */
  disk: { mounted: boolean; freeBytes: number; totalBytes: number };
}

export interface TrayBackend {
  /** `GetTrayStatus` — what the quick panel shows. */
  getTrayStatus(): Promise<TrayStatusDto>;
  /** `PauseSchedule` — no scheduled copies until `until` (ISO; `null`: until resumed). */
  pauseSchedule(until: string | null): Promise<void>;
  /** `ResumeSchedule` — `false` if there was no pause. */
  resumeSchedule(): Promise<boolean>;
  /** "Copiar todo ahora" — how many copies were queued. */
  runAllPlansNow(): Promise<number>;
  /** Shows and focuses the main window, opening `target` in it (`app://navigate`). */
  openMainWindow(target?: NotificationTargetDto): Promise<void>;
  /** The panel measured its content (logical px): the window follows (≤ 520). */
  resizeTrayPanel(height: number): Promise<void>;
  /** Closes the quick panel (Escape). */
  hideTrayPanel(): Promise<void>;
  /** Arka's own "Movimiento reducido" reaches the tray icon. */
  setTrayReducedMotion(reduced: boolean): Promise<void>;
}
