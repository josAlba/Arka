import { describe, expect, it } from 'vitest';
import { isAbsolutePath, normalizeRoot, parentOf } from './paths';

describe('task source paths', () => {
  it('accepts POSIX and Windows absolute paths', () => {
    expect(isAbsolutePath('/var/www')).toBe(true);
    expect(isAbsolutePath('C:\\datos')).toBe(true);
    expect(isAbsolutePath('C:/datos')).toBe(true);
    expect(isAbsolutePath('datos')).toBe(false);
    expect(isAbsolutePath('C:')).toBe(false);
  });

  it('normalises a Windows drive path to the domain form', () => {
    expect(normalizeRoot('C:\\datos\\web')).toBe('/C:/datos/web');
    expect(normalizeRoot('C:/datos/web')).toBe('/C:/datos/web');
    expect(normalizeRoot('  /var/www  ')).toBe('/var/www');
  });

  it('finds the parent of POSIX and drive paths', () => {
    expect(parentOf('/srv/app/data.db')).toBe('/srv/app');
    expect(parentOf('/C:/datos/app.db')).toBe('/C:/datos');
    expect(parentOf('/C:/datos')).toBe('/C:');
    expect(parentOf('/C:/')).toBe('/C:');
    expect(parentOf('/app.db')).toBe('/');
  });
});
