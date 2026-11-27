import { describe, expect, it } from 'vitest';
import { clamp, diagnosticsText, serverLimit, spaceShares, validatePath, withServerLimit } from './settings';

describe('settings helpers', () => {
  it('validates paths', () => {
    expect(validatePath('~/ArkaBackups')).toBeNull();
    expect(validatePath('/Volumes/Backup/Arka')).toBeNull();
    expect(validatePath('backups')).toBe('relative');
    expect(validatePath('  ')).toBe('required');
  });

  it('clamps and rounds', () => {
    expect(clamp(12, 1, 8)).toBe(8);
    expect(clamp(0, 1, 8)).toBe(1);
    expect(clamp(2.6, 1, 8)).toBe(3);
  });

  it('per-server overrides fall back to the default and clear when equal', () => {
    const s = { perServerConcurrency: 1, serverConcurrency: { a: 3 } };
    expect(serverLimit(s, 'a')).toBe(3);
    expect(serverLimit(s, 'b')).toBe(1);
    expect(withServerLimit(s, 'b', 2)).toEqual({ a: 3, b: 2 });
    expect(withServerLimit(s, 'a', 1)).toEqual({});
    expect(withServerLimit(s, 'a', 99)).toEqual({ a: 8 });
  });

  it('splits the volume in shares', () => {
    const s = spaceShares(100, 60, 10);
    expect(s.arka).toBeCloseTo(0.1);
    expect(s.free).toBeCloseTo(0.6);
    expect(s.other).toBeCloseTo(0.3);
    expect(spaceShares(0, 0, 0)).toEqual({ arka: 0, other: 0, free: 0 });
  });

  it('aligns the diagnostics text', () => {
    expect(diagnosticsText([['a', '1'], ['long', '2']])).toBe('a     1\nlong  2');
  });
});
