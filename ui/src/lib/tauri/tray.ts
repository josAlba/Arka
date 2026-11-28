/**
 * Arka in the background over the generated `commands.*` (SDD §14.15): the quick panel, the
 * pause and the window.
 */
import { commands } from '@/bindings';
import type { TrayBackend, TrayStatusDto } from '@/lib/contracts-tray';
import { withoutNulls } from './containers';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriTray(): TrayBackend {
  return {
    getTrayStatus: async (): Promise<TrayStatusDto> => {
      const s = await call(commands.getTrayStatus());
      return withoutNulls({ ...s, latestAlerts: s.latestAlerts.map((a) => withoutNulls(a)) });
    },
    pauseSchedule: async (until) => {
      await call(commands.pauseSchedule(until));
    },
    resumeSchedule: () => call(commands.resumeSchedule()),
    runAllPlansNow: () => call(commands.runAllPlansNow()),
    openMainWindow: async (target) => {
      await call(commands.openMainWindow(target ?? null));
    },
    resizeTrayPanel: async (height) => {
      await call(commands.resizeTrayPanel(height));
    },
    hideTrayPanel: async () => {
      await call(commands.hideTrayPanel());
    },
    setTrayReducedMotion: async (reduced) => {
      await call(commands.setTrayReducedMotion(reduced));
    },
  };
}
