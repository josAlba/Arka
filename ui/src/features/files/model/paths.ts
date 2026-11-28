/** Paths of the explorer (absolute, `/`-separated; Windows drives as `/C:/…`). Pure. */

export interface Crumb {
  label: string;
  path: string;
}

/** `/var/www/shop` → `/`, `var`, `www`, `shop`. */
export function crumbs(path: string): Crumb[] {
  const out: Crumb[] = [{ label: '/', path: '/' }];
  let current = '';
  for (const part of path.split('/').filter(Boolean)) {
    current += `/${part}`;
    out.push({ label: part, path: current });
  }
  return out;
}

export function parentOf(path: string): string | null {
  if (path === '/' || /^\/[A-Za-z]:$/.test(path)) return null;
  const i = path.lastIndexOf('/');
  return i <= 0 ? '/' : path.slice(0, i);
}

export function nameOf(path: string): string {
  return path.slice(path.lastIndexOf('/') + 1);
}

export function joinPath(dir: string, name: string): string {
  return dir === '/' ? `/${name}` : `${dir}/${name}`;
}

/** A control character (C0 or DEL). */
export function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

/** What the user typed in the path bar: absolute, without `.`/`..`, no trailing slash. `null` if invalid. */
export function normalizePath(raw: string): string | null {
  const trimmed = raw.trim().replace(/\\/g, '/');
  const drive = /^[A-Za-z]:\//.test(trimmed) ? `/${trimmed}` : trimmed;
  if (!drive.startsWith('/') || hasControl(drive)) return null;
  const parts: string[] = [];
  for (const part of drive.split('/')) {
    if (part === '' || part === '.') continue;
    if (part === '..') return null;
    parts.push(part);
  }
  return `/${parts.join('/')}`;
}

/** A new name is valid: not empty, not `.`/`..`, no `/` `\` nor control characters, ≤ 255 bytes, no outer spaces. */
export function nameProblem(name: string): 'empty' | 'reserved' | 'invalidChars' | 'tooLong' | 'spaces' | null {
  if (name.length === 0) return 'empty';
  if (name === '.' || name === '..') return 'reserved';
  if (/[/\\]/.test(name) || hasControl(name)) return 'invalidChars';
  if (new TextEncoder().encode(name).length > 255) return 'tooLong';
  if (name.trim() !== name) return 'spaces';
  return null;
}

/** `0o754` → `rwxr-xr--`. */
export function permissions(mode: number | undefined): string {
  if (mode === undefined) return '';
  const bits = 'rwxrwxrwx';
  let out = '';
  for (let i = 0; i < 9; i++) out += mode & (1 << (8 - i)) ? bits[i] : '-';
  return out;
}

/** The path relative to a task root (`null` outside it). */
export function relativeTo(path: string, root: string): string | null {
  if (root === '/') return path.replace(/^\/+/, '');
  if (path === root) return '';
  return path.startsWith(`${root}/`) ? path.slice(root.length + 1) : null;
}
