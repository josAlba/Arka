/** Names and validation of the databases a restore creates. Pure. */

/** MySQL identifiers Arka accepts for a new database (no quoting needed). */
const DB_NAME = /^[A-Za-z0-9_$]{1,64}$/;

export function isValidDbName(name: string): boolean {
  return DB_NAME.test(name.trim());
}

/** `YYYYMMDD` of an instant, in local time. */
export function compactDate(iso: string): string {
  const d = new Date(Date.parse(iso));
  return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
}

/**
 * "Crear una BD nueva": `shop_restaurada_20261126` (the date of the version restored), cut so
 * it stays a valid identifier of at most 64 characters.
 */
export function proposedDbName(database: string, versionCreatedAt: string): string {
  const suffix = `_restaurada_${compactDate(versionCreatedAt)}`;
  const base = database.replace(/[^A-Za-z0-9_$]/g, '_').slice(0, 64 - suffix.length) || 'bd';
  return `${base}${suffix}`;
}

/** A name not in `taken`: `name`, then `name_2`, `name_3`… */
export function uniqueDbName(name: string, taken: ReadonlySet<string>): string {
  if (!taken.has(name)) return name;
  for (let i = 2; i < 100; i++) {
    const suffix = `_${i}`;
    const candidate = `${name.slice(0, 64 - suffix.length)}${suffix}`;
    if (!taken.has(candidate)) return candidate;
  }
  return name;
}

// --- SQLite files (ADR-007) ----------------------------------------------------------------

/** The name of a path (`/srv/app/data.db` → `data.db`). */
export function fileName(path: string): string {
  return path.trim().replace(/\/+$/, '').split('/').pop() ?? '';
}

/**
 * "Crear un fichero nuevo" of a SQLite version: next to the original, with the date of the
 * version (`/srv/app/data_restaurada_20261126.db`).
 */
export function proposedSqlitePath(path: string, versionCreatedAt: string): string {
  const name = fileName(path);
  const dir = path.trim().slice(0, path.trim().length - name.length).replace(/\/+$/, '') || '';
  const dot = name.lastIndexOf('.');
  const [stem, ext] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name || 'datos', ''];
  return `${dir}/${stem}_restaurada_${compactDate(versionCreatedAt)}${ext}`;
}

/** An absolute path to a file (not a folder) whose name Arka accepts (no control characters). */
export function isValidSqlitePath(path: string): boolean {
  const p = path.trim();
  const name = fileName(p);
  // eslint-disable-next-line no-control-regex -- control characters are exactly what is refused
  return p.startsWith('/') && !p.endsWith('/') && name.length > 0 && name.length <= 64 && !/[\u0000-\u001f`\\]/.test(p) && !p.split('/').includes('..');
}
