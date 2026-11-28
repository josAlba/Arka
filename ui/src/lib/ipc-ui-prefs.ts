/**
 * Interface preferences (SDD §14.3 "Disposición personal") over the `Backend` port: read once
 * with react-query, written by the feature's coalesced writer (500 ms).
 */
import { useQuery } from '@tanstack/react-query';
import { getBackend } from './ipc';

export const uiPrefsKeys = {
  all: ['uiPrefs'] as const,
  one: (key: string) => ['uiPrefs', key] as const,
};

/** The stored JSON of `key` (`null`: never saved). Read once: the feature owns it afterwards. */
export function useUiPreferences(key: string, options: { enabled?: boolean } = {}) {
  return useQuery({
    queryKey: uiPrefsKeys.one(key),
    queryFn: () => getBackend().getUiPreferences(key),
    staleTime: Infinity,
    gcTime: Infinity,
    retry: 1,
    enabled: options.enabled ?? true,
  });
}

/** `SetUiPreferences` (not a hook: the coalesced writer calls it outside React). */
export function writeUiPreferences(key: string, value: string | null): Promise<void> {
  return getBackend().setUiPreferences(key, value);
}
