/** SQLite files as a source (ADR-007): pure helpers of the wizard. */

/** File extensions that usually hold a SQLite database (only a hint: any file is accepted). */
export const SQLITE_EXTENSIONS = ['sqlite', 'db', 'sqlite3', 'db3'] as const;

/** Whether a file name looks like a SQLite database (`app.db`, `notas.sqlite`). */
export function looksLikeSqlite(name: string): boolean {
  const ext = name.toLowerCase().split('.').pop() ?? '';
  return name.includes('.') && SQLITE_EXTENSIONS.some((e) => e === ext);
}

export { parentOf } from './paths';
