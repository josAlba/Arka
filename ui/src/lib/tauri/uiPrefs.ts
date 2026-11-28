/** Interface preferences over the generated `commands.*` (SDD §14.3, §15). */
import { commands } from '@/bindings';
import type { UiPrefsBackend } from '@/lib/contracts-ui-prefs';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriUiPrefs(): UiPrefsBackend {
  return {
    getUiPreferences: (key) => call(commands.getUiPreferences(key)),
    setUiPreferences: async (key, value) => {
      await call(commands.setUiPreferences(key, value));
    },
  };
}
