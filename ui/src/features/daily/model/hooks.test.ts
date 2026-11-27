import { describe, expect, it } from 'vitest';
import { cleanHooks, hookWarnings, isShell, looksLikeSecret, newHook } from './hooks';

describe('scripts editor model', () => {
  it('recognises shells', () => {
    expect(isShell('/bin/bash')).toBe(true);
    expect(isShell('C:\\Windows\\System32\\cmd.exe')).toBe(true);
    expect(isShell('/usr/bin/docker')).toBe(false);
  });

  it('warns about secrets like the backend refuses them', () => {
    expect(looksLikeSecret(['--password=S3cret'])).toBe(true);
    expect(looksLikeSecret(['--password', 'S3cret'])).toBe(true);
    expect(looksLikeSecret(['-pS3cret!'])).toBe(true);
    expect(looksLikeSecret(['https://u:p@example.com'])).toBe(true);
    expect(looksLikeSecret(['-p', '5432'])).toBe(false);
    expect(looksLikeSecret(['-prune'])).toBe(false);
    expect(looksLikeSecret(['--password-file', '/etc/pw'])).toBe(false);
    expect(looksLikeSecret(['--token', '{plan}'])).toBe(false);
  });

  it('lists the warnings and cleans the draft', () => {
    expect(hookWarnings({ ...newHook(), program: 'sh', args: ['-c', 'echo'] })).toEqual(['shell']);
    expect(cleanHooks({ before: { ...newHook(), program: '  ' } })).toBeUndefined();
    expect(cleanHooks({ after: { ...newHook(), program: ' notify ', args: ['', '{outcome}'] } })).toEqual({
      after: { program: 'notify', args: ['{outcome}'], timeoutSecs: 60, onFailure: 'warnAndContinue' },
    });
  });
});
