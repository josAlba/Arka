import { describe, expect, it } from 'vitest';
import { applyToAll, initialConflicts, uploadItems } from './conflicts';
import { diffLines, hunks } from './diff';
import { languageOf, looksTextual } from './languages';
import { crumbs, joinPath, nameOf, nameProblem, normalizePath, parentOf, permissions, relativeTo } from './paths';

describe('paths', () => {
  it('breadcrumbs, parents and joins', () => {
    expect(crumbs('/var/www')).toEqual([{ label: '/', path: '/' }, { label: 'var', path: '/var' }, { label: 'www', path: '/var/www' }]);
    expect(parentOf('/var/www')).toBe('/var');
    expect(parentOf('/var')).toBe('/');
    expect(parentOf('/')).toBeNull();
    expect(parentOf('/C:')).toBeNull();
    expect(joinPath('/', 'a')).toBe('/a');
    expect(nameOf('/var/www/a.php')).toBe('a.php');
    expect(relativeTo('/var/www/shop/.env', '/var/www')).toBe('shop/.env');
    expect(relativeTo('/etc/x', '/var/www')).toBeNull();
  });

  it('normalises what is typed and refuses `..` and control characters', () => {
    expect(normalizePath(' /var//www/./shop/ ')).toBe('/var/www/shop');
    expect(normalizePath('C:\\Users\\ana')).toBe('/C:/Users/ana');
    expect(normalizePath('var/www')).toBeNull();
    expect(normalizePath('/var/../etc')).toBeNull();
    expect(normalizePath('/a\u0007b')).toBeNull();
  });

  it('validates names', () => {
    expect(nameProblem('informe (1).pdf')).toBeNull();
    expect(nameProblem('')).toBe('empty');
    expect(nameProblem('..')).toBe('reserved');
    expect(nameProblem('a/b')).toBe('invalidChars');
    expect(nameProblem(' a')).toBe('spaces');
    expect(nameProblem('ñ'.repeat(128))).toBe('tooLong');
  });

  it('permissions', () => {
    expect(permissions(0o754)).toBe('rwxr-xr--');
    expect(permissions(0o600)).toBe('rw-------');
    expect(permissions(undefined)).toBe('');
  });
});

describe('languages', () => {
  it('by extension and by name', () => {
    expect(languageOf('index.php')).toBe('php');
    expect(languageOf('.env.production')).toBe('env');
    expect(languageOf('nginx.conf')).toBe('nginx');
    expect(languageOf('.htaccess')).toBe('apache');
    expect(languageOf('docker-compose.yml')).toBe('yaml');
    expect(languageOf('Dockerfile')).toBe('dockerfile');
    expect(languageOf('README.md')).toBe('markdown');
    expect(languageOf('photo.jpg')).toBe('plain');
    expect(languageOf('.arkaignore')).toBe('arkaignore');
    expect(languageOf('.gitignore')).toBe('arkaignore');
    expect(looksTextual('laravel.log')).toBe(true);
    expect(looksTextual('photo.jpg')).toBe(false);
  });
});

describe('diff', () => {
  it('finds added and removed lines', () => {
    const d = diffLines('a\nb\nc\nd', 'a\nB\nc\nd\ne');
    expect(d.truncated).toBe(false);
    expect(d.lines.map((l) => `${l.kind[0]}${l.text}`)).toEqual(['sa', 'db', 'aB', 'sc', 'sd', 'ae']);
    expect([d.added, d.removed]).toEqual([2, 1]);
    expect(diffLines('same', 'same').lines.every((l) => l.kind === 'same')).toBe(true);
  });

  it('folds the unchanged lines far from a change', () => {
    const before = Array.from({ length: 20 }, (_, i) => `l${i}`).join('\n');
    const after = before.replace('l10', 'L10');
    const h = hunks(diffLines(before, after).lines, 2);
    expect(h[0]).toEqual({ kind: 'fold', count: 8 });
    expect(h.at(-1)).toEqual({ kind: 'fold', count: 7 });
  });
});

describe('upload conflicts', () => {
  const items = [
    { localPath: '/a/index.php', name: 'index.php', isDir: false, size: 1, files: 1, exists: true },
    { localPath: '/a/new.txt', name: 'new.txt', isDir: false, size: 1, files: 1, exists: false },
    { localPath: '/a/fotos', name: 'fotos', isDir: true, size: 9, files: 3, exists: true },
  ];
  it('one choice per taken name, and "apply to all"', () => {
    const s = initialConflicts(items);
    expect(Object.keys(s.choices)).toEqual(['/a/index.php', '/a/fotos']);
    expect(uploadItems(items, applyToAll(s, 'skip'))).toEqual([
      { localPath: '/a/index.php', conflict: 'skip' },
      { localPath: '/a/new.txt', conflict: 'overwrite' },
      { localPath: '/a/fotos', conflict: 'skip' },
    ]);
  });
});
