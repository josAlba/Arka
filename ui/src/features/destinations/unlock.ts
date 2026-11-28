/**
 * Unlocking an encrypted destination on demand (SDD §16.1.3): a command that fails with
 * `destination_locked` (restore, data explorer, transfer…) asks for the password in one
 * global dialog and, once unlocked, runs again.
 */
import { create } from 'zustand';
import { lockedDestination } from '@/lib/errors';

interface UnlockRequest {
  destinationId: string;
  /** Runs the original action again after unlocking. */
  retry?: () => void;
}

interface UnlockUi {
  request: UnlockRequest | null;
  ask: (destinationId: string, retry?: () => void) => void;
  close: () => void;
}

export const useUnlockUi = create<UnlockUi>((set) => ({
  request: null,
  ask: (destinationId, retry) => set({ request: { destinationId, ...(retry ? { retry } : {}) } }),
  close: () => set({ request: null }),
}));

/** Opens the unlock dialog when `error` is `destination_locked`; `true` if it did. */
export function askUnlockIfLocked(error: unknown, retry?: () => void): boolean {
  const id = lockedDestination(error);
  if (!id) return false;
  useUnlockUi.getState().ask(id, retry);
  return true;
}
