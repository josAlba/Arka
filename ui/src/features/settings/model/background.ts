/** Ajustes → Segundo plano: the texts that depend on the system (SDD §14.15). */
import { backgroundSystem, type Platform } from '@/lib/platform';

/** Keys (namespace `tray`) of the login item and its notes for each system. */
export function backgroundKeys(p: Platform) {
  const os = backgroundSystem(p);
  return {
    os,
    login: `settings.login.${os}`,
    loginHint: `settings.loginHint.${os}`,
    closeNote: `settings.closeNote.${os}`,
  } as const;
}
