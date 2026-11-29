/** SQLite files as a source (ADR-007): pure helpers of the wizard. */

/** File extensions that usually hold a SQLite database (only a hint: any file is accepted). */
export const SQLITE_EXTENSIONS = ['sqlite', 'db', 'sqlite3', 'db3'] as const;

/** Whether a file name looks like a SQLite database (`app.db`, `notas.sqlite`). */
export function looksLikeSqlite(name: string): boolean {
  const ext = name.toLowerCase().split('.').pop() ?? '';
  return name.includes('.') && SQLITE_EXTENSIONS.some((e) => e === ext);
}

/** The folder of a path (`/a/b/c.db` → `/a/b`; the root of a file at the top). */
export function parentOf(path: string): string {
  const trimmed = path.replace(/\/+$/, '');
  const i = trimmed.lastIndexOf('/');
  return i <= 0 ? '/' : trimmed.slice(0, i);
}
