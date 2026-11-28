/**
 * `.arkaignore` files (SDD §6.3.2) on the UI side: the same syntax as `.gitignore` and the
 * same rules as the backend (`IgnoreRules`, Rust): parsing with the problem of each line
 * (live validation in the editors), matching (the mock backend) and the templates of the
 * editor. Pure.
 */

/** Name of the ignore files of Arka. */
export const ARKAIGNORE = '.arkaignore';
/** Largest ignore file (bytes) and most rules, as the backend. */
export const IGNORE_MAX_BYTES = 256 * 1024;
export const IGNORE_MAX_RULES = 10_000;

/** Why a line is not a rule (i18n key under `ignore.issue.*`). */
export type IgnoreIssueCode = 'empty' | 'trailingBackslash' | 'unclosedClass' | 'doubleSlash' | 'tooMany';

export interface IgnoreIssue {
  /** From 1. */
  line: number;
  code: IgnoreIssueCode;
}

export interface IgnoreRule {
  line: number;
  /** As written (no trailing spaces), `!` included. */
  pattern: string;
  negated: boolean;
  dirOnly: boolean;
  regex: RegExp;
}

export interface ParsedIgnore {
  rules: IgnoreRule[];
  issues: IgnoreIssue[];
}

/** Drops the trailing spaces that are not escaped (and a trailing `\r`). */
function trimTrailingSpaces(raw: string): string {
  const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
  let end = 0;
  for (let i = 0; i < line.length; ) {
    if (line[i] === '\\' && i + 1 < line.length) {
      i += 2;
      end = i;
    } else if (line[i] === ' ') {
      i += 1;
    } else {
      i += 1;
      end = i;
    }
  }
  return line.slice(0, end);
}

type Token = { t: 'lit'; v: string } | { t: 'star' } | { t: 'any' } | { t: 'slash' } | { t: 'class'; v: string };

const REGEX_SPECIAL = /[.*+?^${}()|[\]\\/]/g;

function tokenize(pattern: string): Token[] | IgnoreIssueCode {
  const out: Token[] = [];
  for (let i = 0; i < pattern.length; i++) {
    const c = pattern[i] ?? '';
    if (c === '\\') {
      const next = pattern[i + 1];
      if (next === undefined) return 'trailingBackslash';
      out.push({ t: 'lit', v: next });
      i++;
    } else if (c === '*') {
      out.push({ t: 'star' });
    } else if (c === '?') {
      out.push({ t: 'any' });
    } else if (c === '/') {
      out.push({ t: 'slash' });
    } else if (c === '[') {
      let negation = '';
      let members = '';
      let bracket = false;
      let closed = false;
      let first = true;
      let j = i + 1;
      for (; j < pattern.length; j++) {
        const d = pattern[j] ?? '';
        if (d === ']' && !first) {
          closed = true;
          break;
        }
        if (d === '/') break;
        if (first && !members && !negation && (d === '!' || d === '^')) {
          negation = '^';
          continue;
        }
        first = false;
        if (d === '\\') {
          const next = pattern[j + 1];
          if (next === undefined) return 'trailingBackslash';
          if (next === ']') bracket = true;
          else members += next;
          j++;
        } else if (d === ']') {
          bracket = true;
        } else {
          members += d;
        }
      }
      if (!closed) return 'unclosedClass';
      const escaped = members.replace(/[\\\]^]/g, (m) => `\\${m}`);
      out.push({ t: 'class', v: `[${negation}${bracket ? '\\]' : ''}${escaped}]` });
      i = j;
    } else {
      out.push({ t: 'lit', v: c });
    }
  }
  return out;
}

function segmentSource(tokens: Token[]): string {
  if (tokens.length >= 2 && tokens.every((t) => t.t === 'star')) return '**';
  let out = '';
  let previousStar = false;
  for (const token of tokens) {
    if (token.t === 'star') {
      if (!previousStar) out += '[^/]*';
      previousStar = true;
      continue;
    }
    previousStar = false;
    if (token.t === 'lit') out += token.v.replace(REGEX_SPECIAL, '\\$&');
    else if (token.t === 'any') out += '[^/]';
    else if (token.t === 'class') out += token.v;
  }
  return out;
}

/** A rule (a line that is not blank nor a comment). */
function compile(line: number, pattern: string): IgnoreRule | IgnoreIssueCode {
  const negated = pattern.startsWith('!');
  const tokens = tokenize(negated ? pattern.slice(1) : pattern);
  if (typeof tokens === 'string') return tokens;
  let anchored = false;
  if (tokens[0]?.t === 'slash') {
    anchored = true;
    tokens.shift();
  }
  let dirOnly = false;
  if (tokens[tokens.length - 1]?.t === 'slash') {
    dirOnly = true;
    tokens.pop();
  }
  if (tokens.length === 0) return 'empty';
  if (tokens.some((t) => t.t === 'slash')) anchored = true;
  const segments: Token[][] = [[]];
  for (const token of tokens) {
    if (token.t === 'slash') segments.push([]);
    else segments[segments.length - 1]?.push(token);
  }
  if (segments.some((s) => s.length === 0)) return 'doubleSlash';
  const parts = segments.map(segmentSource);
  let source = '';
  parts.forEach((part, i) => {
    const last = i === parts.length - 1;
    if (part === '**') {
      if (parts.length === 1) source += '.*';
      else if (i === 0) source += '(?:.*/)?';
      else if (last) source += '/.+';
      else source += '/(?:.*/)?';
    } else {
      if (i > 0 && parts[i - 1] !== '**') source += '/';
      source += part;
    }
  });
  if (!anchored && !source.startsWith('(?:.*/)?') && source !== '.*') source = `(?:.*/)?${source}`;
  return { line, pattern, negated, dirOnly, regex: new RegExp(`^${source}$`, 'u') };
}

/** The rules of an ignore file and the problem of every line that is not one. */
export function parseIgnore(text: string): ParsedIgnore {
  const rules: IgnoreRule[] = [];
  const issues: IgnoreIssue[] = [];
  const lines = text.replace(/^\uFEFF/, '').split('\n');
  for (const [index, raw] of lines.entries()) {
    const line = index + 1;
    const trimmed = trimTrailingSpaces(raw);
    if (!trimmed || trimmed.startsWith('#')) continue;
    if (rules.length >= IGNORE_MAX_RULES) {
      issues.push({ line, code: 'tooMany' });
      break;
    }
    const rule = compile(line, trimmed);
    if (typeof rule === 'string') issues.push({ line, code: rule });
    else rules.push(rule);
  }
  return { rules, issues };
}

/** The last rule that matches `rel` (relative to the folder of the file): it decides. */
export function lastMatch(rules: readonly IgnoreRule[], rel: string, isDir: boolean): IgnoreRule | undefined {
  for (let i = rules.length - 1; i >= 0; i--) {
    const rule = rules[i];
    if (rule && (isDir || !rule.dirOnly) && rule.regex.test(rel)) return rule;
  }
  return undefined;
}

/** Ignore files of a tree by folder (`''` = the root). */
export type IgnoreTree = ReadonlyMap<string, readonly IgnoreRule[]>;

export interface IgnoreDecision {
  /** The folder of the ignore file (relative to the root). */
  dir: string;
  rule: IgnoreRule;
}

function parentOf(rel: string): string | undefined {
  if (!rel) return undefined;
  const i = rel.lastIndexOf('/');
  return i === -1 ? '' : rel.slice(0, i);
}

/** The rule that decides `rel` (the deepest ignore file first). */
export function decide(tree: IgnoreTree, rel: string, isDir: boolean): IgnoreDecision | undefined {
  for (let dir = parentOf(rel); dir !== undefined; dir = parentOf(dir)) {
    const rules = tree.get(dir);
    if (!rules) continue;
    const inner = dir ? rel.slice(dir.length + 1) : rel;
    const rule = lastMatch(rules, inner, isDir);
    if (rule) return { dir, rule };
  }
  return undefined;
}

/** `rel` or one of its folders is excluded (a walker never enters an excluded folder). */
export function isPathIgnored(tree: IgnoreTree, rel: string, isDir: boolean): IgnoreDecision | undefined {
  const parts = rel.split('/');
  for (let i = 1; i < parts.length; i++) {
    const d = decide(tree, parts.slice(0, i).join('/'), true);
    if (d && !d.rule.negated) return d;
  }
  const d = decide(tree, rel, isDir);
  return d && !d.rule.negated ? d : undefined;
}

/** A rule that excludes the whole folder it is in (`*`, `/*`, `**`, `/`…). */
export function isCatchAll(line: string): boolean {
  const t = trimTrailingSpaces(line).trim();
  return ['*', '/*', '**', '/**', '**/*', '/**/*', '*/', '/*/', '**/'].includes(t);
}

// --- Templates of the editor ----------------------------------------------------------------

export type IgnoreTemplateKey = 'web' | 'node' | 'python' | 'system' | 'temp' | 'git';

export const IGNORE_TEMPLATES: Readonly<Record<IgnoreTemplateKey, readonly string[]>> = {
  web: ['vendor/', 'cache/', '*.log', 'storage/framework/'],
  node: ['node_modules/', '.next/', 'dist/'],
  python: ['__pycache__/', '.venv/', '*.pyc'],
  system: ['.DS_Store', 'Thumbs.db', 'desktop.ini', '$RECYCLE.BIN/'],
  temp: ['*.tmp', '*.swp', '~*'],
  git: ['.git/'],
};

export const IGNORE_TEMPLATE_KEYS = Object.keys(IGNORE_TEMPLATES) as IgnoreTemplateKey[];

/** The rules of `text` (trimmed, comments left out). */
function existingRules(text: string): Set<string> {
  return new Set(
    text
      .split('\n')
      .map((l) => trimTrailingSpaces(l).trim())
      .filter((l) => l && !l.startsWith('#')),
  );
}

/** Which templates are fully in `text` already. */
export function templatesIn(text: string): IgnoreTemplateKey[] {
  const rules = existingRules(text);
  return IGNORE_TEMPLATE_KEYS.filter((k) => IGNORE_TEMPLATES[k].every((r) => rules.has(r)));
}

/**
 * Adds the rules of a template that `text` does not have yet, under a `# <title>` comment;
 * a template already there changes nothing. Templates combine: adding several is the sum.
 */
export function addTemplate(text: string, key: IgnoreTemplateKey, title: string): string {
  const rules = existingRules(text);
  const missing = IGNORE_TEMPLATES[key].filter((r) => !rules.has(r));
  if (missing.length === 0) return text;
  const base = text.replace(/\n*$/, '');
  const block = [`# ${title}`, ...missing].join('\n');
  return base ? `${base}\n\n${block}\n` : `${block}\n`;
}

/** Problems of the file as a whole the editor warns about (not errors). */
export interface IgnoreFileWarnings {
  /** Lines of rules that exclude everything below the folder. */
  catchAll: number[];
  /** The file is above the root of the task: it does not apply to it. */
  outsideRoot: boolean;
  /** Larger than {@link IGNORE_MAX_BYTES}. */
  tooLarge: boolean;
}

/** Is `dir` the root of the task or below it? */
export function isUnder(dir: string, root: string): boolean {
  const d = dir.replace(/\/+$/, '') || '/';
  const r = root.replace(/\/+$/, '') || '/';
  return d === r || r === '/' || d.startsWith(`${r}/`);
}

export function fileWarnings(text: string, dir: string, root?: string): IgnoreFileWarnings {
  const catchAll: number[] = [];
  for (const [i, line] of text.split('\n').entries()) if (isCatchAll(line)) catchAll.push(i + 1);
  return {
    catchAll,
    outsideRoot: root !== undefined && root.trim() !== '' && !isUnder(dir, root),
    tooLarge: new TextEncoder().encode(text).length > IGNORE_MAX_BYTES,
  };
}
