import { describe, expect, it } from 'vitest';
import { globToRegExp, selectedByGlobs, validateGlob } from './glob';

describe('globs of a files source', () => {
  it('a name pattern matches at any depth', () => {
    expect(globToRegExp('*.log').test('shop/storage/logs/app.log')).toBe(true);
    expect(globToRegExp('*.log').test('app.log')).toBe(true);
    expect(globToRegExp('*.log').test('app.log.gz')).toBe(false);
  });
  it('a path pattern is anchored at the root', () => {
    expect(globToRegExp('shop/public/*').test('shop/public/index.php')).toBe(true);
    expect(globToRegExp('shop/public/*').test('shop/public/img/a.jpg')).toBe(false);
    expect(globToRegExp('shop/**/*.jpg').test('shop/public/img/a.jpg')).toBe(true);
    expect(globToRegExp('**/cache/*').test('a/b/cache/x')).toBe(true);
  });
  it('a trailing slash means a whole directory', () => {
    expect(globToRegExp('node_modules/').test('shop/node_modules/react/index.js')).toBe(true);
    expect(globToRegExp('shop/storage/cache/').test('shop/storage/cache/x/y')).toBe(true);
    expect(globToRegExp('shop/storage/cache/').test('blog/storage/cache/x')).toBe(false);
  });
  it('supports ? and {a,b}', () => {
    expect(globToRegExp('*.{jpg,png}').test('a/b.png')).toBe(true);
    expect(globToRegExp('img-?.jpg').test('img-1.jpg')).toBe(true);
    expect(globToRegExp('img-?.jpg').test('img-12.jpg')).toBe(false);
  });
  it('include ∧ ¬exclude', () => {
    expect(selectedByGlobs('a/b.php', [], [])).toBe(true);
    expect(selectedByGlobs('a/b.php', ['*.jpg'], [])).toBe(false);
    expect(selectedByGlobs('a/node_modules/b.js', [], ['node_modules/'])).toBe(false);
    expect(selectedByGlobs('a/b.jpg', ['*.jpg', '*.png'], ['a/*'])).toBe(false);
  });
  it('validates patterns', () => {
    expect(validateGlob('  ')).toBe('empty');
    expect(validateGlob('*.{jpg,png')).toBe('unbalanced');
    expect(validateGlob('**/*.jpg')).toBeNull();
  });
});
