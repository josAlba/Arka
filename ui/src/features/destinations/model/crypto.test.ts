import { describe, expect, it } from 'vitest';
import { encryptionIssue, looksLikeRecoveryKey, NO_ENCRYPTION, normalizeRecoveryKey, passwordAccepted, passwordStrength, shortKey, strengthLabel, warnsUnencrypted } from './crypto';

describe('password strength (same scale as the domain)', () => {
  it('matches the cases of `password_strength`', () => {
    expect(passwordStrength('')).toBe(0);
    expect(passwordStrength('abc12')).toBe(0);
    expect(passwordStrength('aaaaaaaaaaaaaaaa')).toBe(1);
    expect(passwordStrength('abababababababab')).toBe(1);
    expect(passwordStrength('password')).toBe(1);
    expect(passwordStrength('Arka-backup-2026')).toBeGreaterThanOrEqual(3);
    expect(passwordStrength('caballo bateria grapa correcto')).toBe(4);
  });

  it('accepts what `check_password` accepts', () => {
    expect(passwordAccepted('short')).toBe(false);
    expect(passwordAccepted('aaaaaaaaaaaaaaaa')).toBe(false);
    expect(passwordAccepted('onlylowercaseletters')).toBe(true);
    expect(passwordAccepted('Tr3s-Tigres-Tristes')).toBe(true);
    expect(passwordAccepted('abcdefghij')).toBe(false);
  });

  it('labels the meter', () => {
    expect(strengthLabel('')).toBe('empty');
    expect(strengthLabel('abcdefghij')).toBe('weak');
    expect(strengthLabel('Tr3s-Tigres-Tristes')).toBe('strong');
  });
});

describe('the encryption step', () => {
  it('blocks until the password is strong, repeated and the sheet saved', () => {
    expect(encryptionIssue(NO_ENCRYPTION)).toBeNull();
    const on = { ...NO_ENCRYPTION, on: true };
    expect(encryptionIssue({ ...on, password: 'short', confirm: 'short' })).toBe('weak');
    expect(encryptionIssue({ ...on, password: 'Tr3s-Tigres-Tristes', confirm: 'otra' })).toBe('mismatch');
    expect(encryptionIssue({ ...on, password: 'Tr3s-Tigres-Tristes', confirm: 'Tr3s-Tigres-Tristes' })).toBe('unsaved');
    expect(encryptionIssue({ ...on, password: 'Tr3s-Tigres-Tristes', confirm: 'Tr3s-Tigres-Tristes', saved: true })).toBeNull();
  });

  it('recovery keys and short ids', () => {
    const words = Array.from({ length: 24 }, (_, i) => `Palabra${i}`).join(',  ');
    expect(looksLikeRecoveryKey(words)).toBe(true);
    expect(normalizeRecoveryKey('  Uno  DOS-tres ')).toBe('uno dos tres');
    expect(looksLikeRecoveryKey('uno dos')).toBe(false);
    expect(shortKey('ab12cd34ef567890')).toBe('ab12…');
  });

  it('warns about copies in clear only off this Mac', () => {
    expect(warnsUnencrypted({ kind: 'usbStick', encrypted: false, versions: 3 })).toBe(true);
    expect(warnsUnencrypted({ kind: 'usbStick', encrypted: true, versions: 3 })).toBe(false);
    expect(warnsUnencrypted({ kind: 'thisMac', encrypted: false, versions: 3 })).toBe(false);
    expect(warnsUnencrypted({ kind: 'sftp', encrypted: false, versions: 0 })).toBe(false);
  });
});
