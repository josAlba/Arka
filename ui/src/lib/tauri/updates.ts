/** Automatic updates over the generated `commands.*` and `events.*` (SDD §16.3). */
import type { UnlistenFn } from '@tauri-apps/api/event';
import { commands, events } from '@/bindings';
import type { UpdatesBackend } from '@/lib/contracts-updates';
import type { Unsubscribe } from '@/lib/ipc';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriUpdates(subscribe: (listen: () => Promise<UnlistenFn>) => Unsubscribe): UpdatesBackend {
  return {
    getUpdateStatus: () => call(commands.getUpdateStatus()),
    checkForUpdates: () => call(commands.checkForUpdates()),
    installUpdate: async () => {
      await call(commands.installUpdate());
    },
    cancelUpdate: async () => {
      await call(commands.cancelUpdate());
    },
    setAutomaticUpdates: async (enabled) => {
      await call(commands.setAutomaticUpdates(enabled));
    },
    openReleaseNotes: async () => {
      await call(commands.openReleaseNotes());
    },
    onUpdateStatus: (listener) => subscribe(() => events.updateStatus.listen((e) => listener(e.payload))),
  };
}
