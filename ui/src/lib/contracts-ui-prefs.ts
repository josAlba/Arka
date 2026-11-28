/**
 * Interface preferences (SDD §14.3 "Disposición personal", §15): small JSON documents kept in
 * the app database (`ui_prefs`), not in the browser storage. Hooks in `ipc-ui-prefs.ts`.
 */
export interface UiPrefsBackend {
  /** `GetUiPreferences` — the stored JSON of `key` (`null`: never saved). */
  getUiPreferences(key: string): Promise<string | null>;
  /** `SetUiPreferences` — replaces the JSON object of `key` (`null`: forgets it). */
  setUiPreferences(key: string, value: string | null): Promise<void>;
}
