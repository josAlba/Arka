/** Absolute paths of a task source: POSIX (`/var/www`) or Windows (`C:\datos`, `C:/datos`). */

/** Whether the path is absolute in either form. A bare `C:` is not enough. */
export function isAbsolutePath(path: string): boolean {
  const trimmed = path.trim();
  return trimmed.startsWith('/') || /^[A-Za-z]:[\\/]/.test(trimmed);
}

/**
 * The form the backend stores: a Windows drive path becomes `/C:/datos`, like
 * `RemotePath` in the domain. Any other path is returned trimmed.
 */
export function normalizeRoot(path: string): string {
  const trimmed = path.trim();
  if (!/^[A-Za-z]:[\\/]/.test(trimmed)) return trimmed;
  return `/${trimmed.slice(0, 2)}${trimmed.slice(2).replace(/\\/g, '/')}`;
}

/** The folder of a path (`/a/b/c.db` → `/a/b`; `C:\datos` → `/C:`). */
export function parentOf(path: string): string {
  const trimmed = path.replace(/\/+$/, '');
  const i = trimmed.lastIndexOf('/');
  if (i > 0) return trimmed.slice(0, i);
  return /^\/[A-Za-z]:$/.test(trimmed) ? trimmed : '/';
}
