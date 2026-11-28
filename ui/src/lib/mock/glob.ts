/**
 * Glob matching of a files source (gitignore-like, relative to the root):
 *  - a pattern without "/" matches the file name at any depth (`*.log`);
 *  - a pattern with "/" matches the relative path (`uploads/**`, `** /cache/*`);
 *  - a trailing "/" means "everything below that directory" (`node_modules/`);
 *  - `*` any run of characters except "/", `**` any depth, `?` one character,
 *    `{a,b}` alternatives.
 * Pure; also used by the wizard to validate patterns.
 */

const cache = new Map<string, RegExp>();

function escape(ch: string): string {
  return /[.+^$()|[\]\\]/.test(ch) ? `\\${ch}` : ch;
}

function body(glob: string): string {
  let out = '';
  for (let i = 0; i < glob.length; i++) {
    const ch = glob[i] ?? '';
    if (ch === '*') {
      if (glob[i + 1] === '*') {
        // "**/" → any (possibly empty) directory prefix; "**" alone → anything.
        if (glob[i + 2] === '/') {
          out += '(?:.*/)?';
          i += 2;
        } else {
          out += '.*';
          i += 1;
        }
      } else out += '[^/]*';
    } else if (ch === '?') out += '[^/]';
    else if (ch === '{') {
      const end = glob.indexOf('}', i);
      if (end === -1) {
        out += '\\{';
        continue;
      }
      out += `(?:${glob
        .slice(i + 1, end)
        .split(',')
        .map((alt) => body(alt))
        .join('|')})`;
      i = end;
    } else out += escape(ch);
  }
  return out;
}

export function globToRegExp(pattern: string): RegExp {
  const key = pattern;
  const hit = cache.get(key);
  if (hit) return hit;
  let p = pattern.trim().replace(/^\.\//, '');
  let re: string;
  if (p.endsWith('/')) {
    p = p.slice(0, -1).replace(/^\//, '');
    re = p.includes('/') ? `^${body(p)}/.*$` : `^(?:.*/)?${body(p)}/.*$`;
  } else if (p.includes('/')) {
    re = `^${body(p.replace(/^\//, ''))}$`;
  } else {
    re = `^(?:.*/)?${body(p)}$`;
  }
  const out = new RegExp(re);
  cache.set(key, out);
  return out;
}

export type GlobIssue = 'empty' | 'unbalanced';

export function validateGlob(pattern: string): GlobIssue | null {
  const p = pattern.trim();
  if (p.length === 0) return 'empty';
  if ((p.match(/\{/g)?.length ?? 0) !== (p.match(/\}/g)?.length ?? 0)) return 'unbalanced';
  return null;
}

/** Included if it matches some include (or there is none) and no exclude. */
export function selectedByGlobs(relativePath: string, include: readonly string[], exclude: readonly string[]): boolean {
  const inc = include.filter((g) => g.trim() !== '');
  if (inc.length > 0 && !inc.some((g) => globToRegExp(g).test(relativePath))) return false;
  return !exclude.some((g) => g.trim() !== '' && globToRegExp(g).test(relativePath));
}
