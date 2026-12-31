/**
 * Automatic updates of Arka (RF-60, SDD §16.3): the status, "Buscar actualizaciones", the
 * installation and its preference. Hooks in `ipc-updates.ts`; views in `features/updates`.
 */
import type { UpdateStatusDto } from '@/bindings';
import type { Unsubscribe } from './ipc';

export type { AvailableUpdateDto, InstallSupport, UpdateErrorDto, UpdateFailure, UpdatePhase, UpdateStatusDto } from '@/bindings';

export interface UpdatesBackend {
  /** `get_update_status`. */
  getUpdateStatus(): Promise<UpdateStatusDto>;
  /** Asks GitHub now; a failed check comes in `error`. */
  checkForUpdates(): Promise<UpdateStatusDto>;
  /** Downloads, verifies, waits for the copies, installs and restarts Arka. */
  installUpdate(): Promise<void>;
  /** Stops the download or the wait. */
  cancelUpdate(): Promise<void>;
  /** "Instalar siempre automáticamente". */
  setAutomaticUpdates(enabled: boolean): Promise<void>;
  /** "Novedades", in the browser of the system. */
  openReleaseNotes(): Promise<void>;
  /** `update://status`. */
  onUpdateStatus(listener: (status: UpdateStatusDto) => void): Unsubscribe;
}
