import { describe, expect, it } from 'vitest';
import {
  addTemplate,
  decide,
  fileWarnings,
  IGNORE_MAX_RULES,
  IGNORE_TEMPLATES,
  isCatchAll,
  isPathIgnored,
  parseIgnore,
  templatesIn,
  type IgnoreRule,
} from './ignore';

function tree(files: Record<string, string>): Map<string, IgnoreRule[]> {
  return new Map(Object.entries(files).map(([dir, text]) => [dir, parseIgnore(text).rules]));
}

function check(text: string, cases: [string, boolean, boolean][]) {
  const t = tree({ '': text });
  for (const [path, isDir, ignored] of cases) {
    expect(Boolean(isPathIgnored(t, path, isDir)), `${JSON.stringify(text)} on ${path}`).toBe(ignored);
  }
}

describe('parseIgnore (the semantics of .gitignore, like the backend)', () => {
  it('skips blank lines and comments, keeps escapes and trailing escaped spaces', () => {
    const { rules, issues } = parseIgnore('\n# comment\n   \n\\#hash\n\\!bang\nfoo\\ \nbar   \n');
    expect(issues).toEqual([]);
    expect(rules.map((r) => r.pattern)).toEqual(['\\#hash', '\\!bang', 'foo\\ ', 'bar']);
    check('\\#hash\n\\!bang\nfoo\\ \nbar   \n', [
      ['#hash', false, true],
      ['!bang', false, true],
      ['foo ', false, true],
      ['foo', false, false],
      ['bar', false, true],
    ]);
  });

  it('matches names at any level and anchors rules with a slash', () => {
    check('*.log\nnode_modules\n/top.txt\ndoc/frotz\n', [
      ['a.log', false, true],
      ['x/y/a.log', false, true],
      ['web/node_modules/a.js', false, true],
      ['top.txt', false, true],
      ['sub/top.txt', false, false],
      ['doc/frotz', false, true],
      ['a/doc/frotz', false, false],
    ]);
  });

  it('trailing slash, classes and double stars', () => {
    check('cache/\n[ab]x\n[!q]z\n**/foo\nabc/**\na/**/b\nx**y\n', [
      ['cache', true, true],
      ['cache', false, false],
      ['ax', false, true],
      ['cx', false, false],
      ['rz', false, true],
      ['qz', false, false],
      ['p/q/foo', false, true],
      ['abc', true, false],
      ['abc/d/e', false, true],
      ['a/b', false, true],
      ['a/x/y/b', false, true],
      ['xzzy', false, true],
      ['x/y', false, false],
    ]);
  });

  it('negation, order and directories that cannot be rescued', () => {
    check('*.log\n!keep.log\n', [['keep.log', false, false]]);
    check('!keep.log\n*.log\n', [['keep.log', false, true]]);
    check('build/\n!build/keep.txt\n', [['build/keep.txt', false, true]]);
    check('build/**\n!build/keep.txt\n', [['build/keep.txt', false, false]]);
  });

  it('deeper files override the ones above', () => {
    const t = tree({ '': '*.log\n', web: '!debug.log\n' });
    expect(isPathIgnored(t, 'web/debug.log', false)).toBeUndefined();
    expect(isPathIgnored(t, 'debug.log', false)?.rule.pattern).toBe('*.log');
    expect(decide(t, 'web/debug.log', false)?.dir).toBe('web');
  });

  it('reports the invalid lines with their line number', () => {
    const { rules, issues } = parseIgnore('ok\nbad[\n/\n!\ntrail\\\na//b\n');
    expect(rules).toHaveLength(1);
    expect(issues).toEqual([
      { line: 2, code: 'unclosedClass' },
      { line: 3, code: 'empty' },
      { line: 4, code: 'empty' },
      { line: 5, code: 'trailingBackslash' },
      { line: 6, code: 'doubleSlash' },
    ]);
    const many = Array.from({ length: IGNORE_MAX_RULES + 2 }, (_, i) => `f${i}`).join('\n');
    expect(parseIgnore(many).issues).toEqual([{ line: IGNORE_MAX_RULES + 1, code: 'tooMany' }]);
  });
});

describe('templates of the editor', () => {
  it('combine without repeating rules', () => {
    let text = addTemplate('', 'node', 'Node');
    expect(text).toBe('# Node\nnode_modules/\n.next/\ndist/\n');
    text = addTemplate(text, 'web', 'Web / PHP');
    expect(text).toContain('\n\n# Web / PHP\nvendor/\n');
    // Again: nothing changes.
    expect(addTemplate(text, 'node', 'Node')).toBe(text);
    // Only the missing rules of a template are added.
    const partial = addTemplate('*.tmp\n', 'temp', 'Temporales');
    expect(partial).toBe('*.tmp\n\n# Temporales\n*.swp\n~*\n');
    expect(templatesIn(text).sort()).toEqual(['node', 'web']);
    for (const rules of Object.values(IGNORE_TEMPLATES)) {
      expect(parseIgnore(rules.join('\n')).issues).toEqual([]);
    }
  });
});

describe('warnings of the editor', () => {
  it('flags rules that exclude everything and files outside the task root', () => {
    expect(isCatchAll('*')).toBe(true);
    expect(isCatchAll('/**  ')).toBe(true);
    expect(isCatchAll('*.log')).toBe(false);
    const w = fileWarnings('# x\n*\ncache/\n', '/srv', '/var/www');
    expect(w).toEqual({ catchAll: [2], outsideRoot: true, tooLarge: false });
    expect(fileWarnings('', '/var/www/shop', '/var/www').outsideRoot).toBe(false);
    expect(fileWarnings('', '/var/www', '/var/www/').outsideRoot).toBe(false);
  });
});
