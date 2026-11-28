/**
 * Interface preferences in the browser (SDD §14.3 "Disposición personal"). The real app keeps
 * them in its database; the mock plays that database with its own localStorage entry, so a
 * reload keeps them (as a restart of the app would).
 */
import type { UiPrefsBackend } from '../contracts-ui-prefs';

const STORE_KEY = 'arka.mock.uiPrefs';
const KEY = /^[a-z0-9._-]{1,64}$/;
const MAX_VALUE_BYTES = 256 * 1024;

function readAll(): Record<string, string> {
  try {
    const raw = globalThis.localStorage?.getItem(STORE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : {};
    if (typeof parsed !== 'object' || parsed === null) return {};
    return Object.fromEntries(Object.entries(parsed).filter((e): e is [string, string] => typeof e[1] === 'string'));
  } catch {
    return {};
  }
}

export function createMockUiPrefs(delay: <T>(value: () => T) => Promise<T>): UiPrefsBackend {
  return {
    getUiPreferences: (key) =>
      delay(() => {
        if (!KEY.test(key)) throw new Error(`invalid key: ${key}`);
        return readAll()[key] ?? null;
      }),
    setUiPreferences: (key, value) =>
      delay(() => {
        // The same checks as `SetUiPreferences` (and the JSON one of the store).
        if (!KEY.test(key)) throw new Error(`invalid key: ${key}`);
        const all = readAll();
        if (value === null) delete all[key];
        else {
          if (value.length > MAX_VALUE_BYTES) throw new Error('value too large');
          const parsed: unknown = JSON.parse(value);
          if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) throw new Error('value must be a JSON object');
          all[key] = value;
        }
        try {
          globalThis.localStorage?.setItem(STORE_KEY, JSON.stringify(all));
        } catch {
          // storage unavailable: the preference lives until the reload
        }
      }),
  };
}
