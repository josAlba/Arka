/**
 * The encryption of a destination in the UI (SDD §16.1): the strength scale of a password
 * (the same as the domain's `password_strength`: the backend checks it again) and the
 * formatting of the recovery key.
 */

/** Minimum length of an encryption password (domain `MIN_PASSWORD_CHARS`). */
export const MIN_PASSWORD_CHARS = 12;
/** Minimum strength (domain `MIN_PASSWORD_STRENGTH`). */
export const MIN_PASSWORD_STRENGTH = 3;

const isLower = (c: string) => c !== c.toUpperCase() && c === c.toLowerCase();
const isUpper = (c: string) => c !== c.toLowerCase() && c === c.toUpperCase();
const isDigit = (c: string) => c >= '0' && c <= '9';
const isAlphanumeric = (c: string) => /[\p{L}\p{N}]/u.test(c);

/** Strength of a password, `0` (useless) to `4` (strong). Mirrors the domain. */
export function passwordStrength(password: string): number {
  const chars = [...password];
  const len = chars.length;
  if (len < 8) return 0;
  let classes = 0;
  for (const test of [isLower, isUpper, isDigit, (c: string) => !isAlphanumeric(c)]) {
    if (chars.some(test)) classes += 1;
  }
  const unique = new Set(chars).size;
  // "aaaaaaaaaaaa", "abababababab": too repetitive whatever its length.
  if (unique * 3 < len || unique < 5) return 1;
  const words = password.split(/[\s\-._]/u).filter((w) => [...w].length >= 3).length;
  if (words >= 4 && len >= 20) return 4;
  let score = 1;
  if (len >= MIN_PASSWORD_CHARS) score += 1;
  if (len >= 16 || classes >= 3) score += 1;
  if ((len >= 16 && classes >= 3) || len >= 24 || (classes === 4 && len >= 14)) score += 1;
  return Math.min(score, 4);
}

/** The password is accepted by the backend. */
export function passwordAccepted(password: string): boolean {
  return [...password].length >= MIN_PASSWORD_CHARS && passwordStrength(password) >= MIN_PASSWORD_STRENGTH;
}

/** What the strength step says (`weak` below the minimum). */
export type StrengthLabel = 'empty' | 'weak' | 'fair' | 'good' | 'strong';

export function strengthLabel(password: string): StrengthLabel {
  if (password.length === 0) return 'empty';
  const s = passwordStrength(password);
  if (!passwordAccepted(password)) return 'weak';
  return s >= 4 ? 'strong' : s === 3 ? 'good' : 'fair';
}

/** The 24 words as typed: lower case, single spaces (what the backend normalises). */
export function normalizeRecoveryKey(raw: string): string {
  return raw
    .split(/[\s,-]+/u)
    .filter((w) => w.length > 0)
    .map((w) => w.toLowerCase())
    .join(' ');
}

/** It has the shape of a recovery key (24 words); the backend checks the checksum. */
export function looksLikeRecoveryKey(raw: string): boolean {
  return normalizeRecoveryKey(raw).split(' ').filter(Boolean).length === 24;
}

/** The short id of a key shown in the panel ("clave ab12…"). */
export function shortKey(keyId: string): string {
  return keyId.length > 4 ? `${keyId.slice(0, 4)}…` : keyId;
}

/** Kinds whose copies in clear deserve the discreet warning (SDD §16.2.5). */
export function warnsUnencrypted(d: { kind: string; encrypted: boolean; versions: number }): boolean {
  return !d.encrypted && d.versions > 0 && d.kind !== 'thisMac';
}

/** The *Cifrado* step being filled in. */
export interface EncryptionDraft {
  on: boolean;
  password: string;
  confirm: string;
  remember: boolean;
  saved: boolean;
  previousPassword: string;
}

export const NO_ENCRYPTION: EncryptionDraft = { on: false, password: '', confirm: '', remember: false, saved: false, previousPassword: '' };

/** What still blocks the step (`null`: ready). */
export function encryptionIssue(d: EncryptionDraft): 'weak' | 'mismatch' | 'unsaved' | null {
  if (!d.on) return null;
  if (!passwordAccepted(d.password)) return 'weak';
  if (d.password !== d.confirm) return 'mismatch';
  if (!d.saved) return 'unsaved';
  return null;
}

