/**
 * What `BrowseSource` sees on each simulated server: MySQL databases with their
 * tables, and remote file trees. Deterministic per server (seeded), built lazily.
 */
import type {
  BreakdownItemDto,
  BrowseResultDto,
  DatabaseEntryDto,
  FileEntryDto,
  FileSelectionPreviewDto,
  IgnoredEntryDto,
  IgnoreWarningDto,
  TableEntryDto,
} from '../contracts';
import { ARKAIGNORE, decide, parseIgnore, type IgnoreIssueCode, type IgnoreRule } from '../ignore';
import { selectedByGlobs } from '../glob';
import { between, createRandom, pick, type Random } from './random';

const MB = 1e6;
const GB = 1e9;
const DAY = 86_400_000;

// ---------------------------------------------------------------------------
// Databases
// ---------------------------------------------------------------------------

const TABLE_POOL = [
  'orders', 'order_items', 'customers', 'audit_log', 'products', 'sessions', 'payments', 'invoices', 'addresses',
  'carts', 'cart_items', 'categories', 'coupons', 'shipments', 'refunds', 'reviews', 'wishlists', 'stock_moves',
  'warehouses', 'suppliers', 'tax_rates', 'currencies', 'settings', 'migrations', 'failed_jobs', 'jobs', 'users',
  'password_resets', 'personal_access_tokens', 'roles', 'permissions', 'role_user', 'notifications', 'events',
  'webhooks', 'tokens', 'api_keys', 'rate_limits', 'feature_flags', 'cache', 'cache_locks', 'media', 'tags',
  'taggables', 'pages', 'posts', 'comments', 'contacts', 'deals', 'notes', 'pipelines', 'activities', 'emails',
  'attachments', 'teams', 'team_user', 'subscriptions', 'plans', 'usage_records', 'exports', 'imports', 'logs',
];

interface DbSpec {
  name: string;
  tables: number;
  bytes: number;
  /** Fixed tables first (sizes in bytes), the rest drawn from the pool. */
  fixed?: { name: string; bytes: number; rows: number }[];
}

function buildTables(random: Random, spec: DbSpec): TableEntryDto[] {
  const tables: TableEntryDto[] = (spec.fixed ?? []).map((t) => ({ name: t.name, sizeBytes: t.bytes, rows: t.rows }));
  const used = new Set(tables.map((t) => t.name));
  const fixedBytes = tables.reduce((s, t) => s + t.sizeBytes, 0);
  const remaining = Math.max(spec.bytes - fixedBytes, spec.bytes * 0.05);
  const extra: TableEntryDto[] = [];
  // Deterministic shuffle of the unused pool names (Fisher–Yates on the seed).
  const pool = TABLE_POOL.filter((n) => !used.has(n));
  for (let i = pool.length - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [pool[i], pool[j]] = [pool[j] ?? '', pool[i] ?? ''];
  }
  const weights: number[] = [];
  for (let i = tables.length; i < spec.tables; i++) {
    const k = i - tables.length;
    const base = pool[k % pool.length] ?? 't';
    const name = k < pool.length ? base : `${base}_archive`;
    used.add(name);
    extra.push({ name, sizeBytes: 0, rows: 0 });
    weights.push(Math.pow(random(), 2.6));
  }
  const wsum = weights.reduce((s, w) => s + w, 0) || 1;
  extra.forEach((t, i) => {
    t.sizeBytes = Math.max(16_384, Math.round((remaining * (weights[i] ?? 0)) / wsum));
    t.rows = Math.round(t.sizeBytes / between(random, 90, 420));
  });
  return [...tables, ...extra].sort((a, b) => b.sizeBytes - a.sizeBytes);
}

const SHOP_FIXED = [
  { name: 'orders', bytes: 412 * MB, rows: 1_240_000 },
  { name: 'order_items', bytes: 298 * MB, rows: 3_610_000 },
  { name: 'customers', bytes: 176 * MB, rows: 284_000 },
  { name: 'audit_log', bytes: 141 * MB, rows: 2_100_000 },
  { name: 'products', bytes: 118 * MB, rows: 18_400 },
  { name: 'sessions', bytes: 92 * MB, rows: 410_000 },
  { name: 'payments', bytes: 71 * MB, rows: 1_190_000 },
];

const DB_SPECS: Record<string, DbSpec[]> = {
  'srv-web-01': [
    { name: 'shop', tables: 42, bytes: 1.38 * GB, fixed: SHOP_FIXED },
    { name: 'shop_staging', tables: 42, bytes: 0.21 * GB },
    { name: 'wordpress', tables: 12, bytes: 0.09 * GB },
  ],
  'srv-api-02': [
    {
      name: 'api_prod',
      tables: 28,
      bytes: 640 * MB,
      fixed: [
        { name: 'events', bytes: 260 * MB, rows: 4_900_000 },
        { name: 'tokens', bytes: 120 * MB, rows: 880_000 },
        { name: 'users', bytes: 96 * MB, rows: 210_000 },
        { name: 'webhooks', bytes: 70 * MB, rows: 640_000 },
      ],
    },
    { name: 'api_test', tables: 28, bytes: 38 * MB },
  ],
  // `?newSources=1`: MongoDB collections and the logical databases of Redis.
  'srv-data-01': [
    {
      name: 'shop',
      tables: 5,
      bytes: 1.25 * GB,
      fixed: [
        { name: 'orders', bytes: 820 * MB, rows: 2_410_000 },
        { name: 'customers', bytes: 210 * MB, rows: 312_000 },
        { name: 'events', bytes: 160 * MB, rows: 5_200_000 },
        { name: 'products', bytes: 44 * MB, rows: 18_200 },
        { name: 'carts', bytes: 12 * MB, rows: 9_800 },
      ],
    },
    {
      name: 'analytics',
      tables: 2,
      bytes: 2.3 * GB,
      fixed: [
        { name: 'pageviews', bytes: 1.9 * GB, rows: 41_000_000 },
        { name: 'sessions', bytes: 380 * MB, rows: 6_100_000 },
      ],
    },
    {
      name: 'redis',
      tables: 2,
      bytes: 180 * MB,
      fixed: [
        { name: 'db0', bytes: 150 * MB, rows: 48_210 },
        { name: 'db1', bytes: 30 * MB, rows: 1_904 },
      ],
    },
  ],
  'srv-crm-db': [
    {
      name: 'crm',
      tables: 64,
      bytes: 2.1 * GB,
      fixed: [
        { name: 'contacts', bytes: 820 * MB, rows: 1_100_000 },
        { name: 'deals', bytes: 510 * MB, rows: 640_000 },
        { name: 'notes', bytes: 400 * MB, rows: 1_300_000 },
      ],
    },
  ],
};

function seedOf(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

const dbCache = new Map<string, Map<string, TableEntryDto[]>>();

function databasesOf(serverId: string): Map<string, TableEntryDto[]> {
  const hit = dbCache.get(serverId);
  if (hit) return hit;
  const random = createRandom(seedOf(serverId));
  const specs = DB_SPECS[serverId] ?? [
    { name: 'app', tables: Math.round(between(random, 14, 48)), bytes: between(random, 0.2, 3) * GB },
    { name: 'analytics', tables: Math.round(between(random, 6, 20)), bytes: between(random, 0.5, 6) * GB },
    { name: 'wordpress', tables: 12, bytes: between(random, 40, 180) * MB },
  ];
  const out = new Map<string, TableEntryDto[]>();
  for (const spec of specs) out.set(spec.name, buildTables(random, spec));
  dbCache.set(serverId, out);
  return out;
}

export function listDatabases(serverId: string): DatabaseEntryDto[] {
  return [...databasesOf(serverId)].map(([name, tables]) => ({
    name,
    sizeBytes: tables.reduce((s, t) => s + t.sizeBytes, 0),
    tableCount: tables.length,
  }));
}

export function listTables(serverId: string, database: string): TableEntryDto[] | undefined {
  return databasesOf(serverId).get(database);
}

// ---------------------------------------------------------------------------
// File trees
// ---------------------------------------------------------------------------

interface FileRecord {
  path: string;
  bytes: number;
  mtime: number;
}

interface TreeSpec {
  root: string;
  files: number;
  bytes: number;
  dirs: string[];
  exts: [string, number][]; // extension, weight
}

const WWW: TreeSpec = {
  root: '/var/www',
  files: 18_240,
  bytes: 3.2 * GB,
  dirs: [
    'shop/public/img', 'shop/public/build', 'shop/app/Http', 'shop/app/Models', 'shop/resources/views', 'shop/resources/css',
    'shop/storage/logs', 'shop/storage/cache', 'shop/vendor/laravel', 'shop/vendor/symfony', 'shop/node_modules/react',
    'blog/wp-content/uploads/2026/11', 'blog/wp-content/uploads/2026/10', 'blog/wp-content/themes/arka', 'blog/wp-includes',
  ],
  exts: [['jpg', 30], ['webp', 12], ['png', 10], ['php', 26], ['js', 12], ['css', 4], ['log', 2], ['json', 2], ['svg', 2]],
};

const TREE_SPECS: Record<string, TreeSpec[]> = {
  'srv-web-01': [
    WWW,
    { root: '/home/deploy', files: 420, bytes: 0.12 * GB, dirs: ['.ssh', 'scripts', 'backups/old'], exts: [['sh', 4], ['tar.gz', 1], ['txt', 3]] },
    { root: '/etc', files: 1_240, bytes: 0.02 * GB, dirs: ['nginx/sites-enabled', 'php/8.3/fpm', 'mysql/conf.d', 'ssl/certs'], exts: [['conf', 6], ['ini', 3], ['pem', 1]] },
  ],
  'srv-legacy': [
    { root: '/srv/legacy-app', files: 6_412, bytes: 870 * MB, dirs: ['src', 'templates', 'public/assets', 'cache', 'logs'], exts: [['php', 50], ['tpl', 22], ['js', 10], ['log', 5], ['gif', 8]] },
  ],
  // `?localServer=1`: this Mac, with a photo pen drive (removable sources, SDD §6.3.1).
  'srv-this-mac': [
    { root: '/Users/me/Documents', files: 1_200, bytes: 2.4 * GB, dirs: ['Facturas', 'Proyectos', 'Notas'], exts: [['pdf', 20], ['docx', 6], ['md', 8]] },
    { root: '/Volumes/FOTOS/Fotos', files: 3_480, bytes: 21 * GB, dirs: ['2026/11', '2026/10', '2025/verano'], exts: [['jpg', 60], ['heic', 30], ['mov', 4]] },
  ],
  'srv-nas-media': [
    { root: '/volume1/media', files: 9_412, bytes: 48.6 * GB, dirs: ['video/2026', 'video/2025', 'raw/2026-11', 'raw/2026-10', 'audio/podcast', 'audio/music'], exts: [['mov', 3], ['mp4', 2], ['NEF', 40], ['wav', 18], ['mp3', 8], ['jpg', 20]] },
    { root: '/volume1/docs', files: 2_810, bytes: 6.2 * GB, dirs: ['contabilidad/2026', 'contabilidad/2025', 'contratos', 'escaneos'], exts: [['pdf', 50], ['xlsx', 10], ['docx', 10], ['jpg', 6]] },
  ],
};

function genericTrees(random: Random): TreeSpec[] {
  return [
    { ...WWW, files: Math.round(between(random, 2_000, 12_000)), bytes: between(random, 0.4, 2.4) * GB },
    { root: '/home/deploy', files: 380, bytes: 0.08 * GB, dirs: ['scripts', '.config'], exts: [['sh', 3], ['txt', 2], ['json', 2]] },
    { root: '/srv/data', files: Math.round(between(random, 400, 4_000)), bytes: between(random, 1, 20) * GB, dirs: ['exports', 'uploads', 'tmp'], exts: [['csv', 4], ['json', 3], ['zip', 1], ['tmp', 1]] },
  ];
}

const treeCache = new Map<string, FileRecord[]>();

function buildTree(random: Random, spec: TreeSpec, now: number): FileRecord[] {
  const totalWeight = spec.exts.reduce((s, [, w]) => s + w, 0);
  const files: FileRecord[] = [];
  const weights: number[] = [];
  for (let i = 0; i < spec.files; i++) {
    let r = random() * totalWeight;
    let ext = spec.exts[0]?.[0] ?? 'bin';
    for (const [e, w] of spec.exts) {
      r -= w;
      if (r <= 0) {
        ext = e;
        break;
      }
    }
    const dir = pick(random, spec.dirs);
    files.push({ path: `${spec.root}/${dir}/${ext === 'log' ? 'app' : 'f'}-${i.toString(36)}.${ext}`, bytes: 0, mtime: now - random() * 400 * DAY });
    weights.push(Math.pow(random(), 3) + (ext === 'mov' || ext === 'mp4' ? 4 : 0));
  }
  const wsum = weights.reduce((s, w) => s + w, 0) || 1;
  files.forEach((f, i) => {
    f.bytes = Math.max(512, Math.round((spec.bytes * (weights[i] ?? 0)) / wsum));
  });
  return files;
}

function filesOf(serverId: string): FileRecord[] {
  const hit = treeCache.get(serverId);
  if (hit) return hit;
  const random = createRandom(seedOf(`${serverId}:files`));
  const specs = TREE_SPECS[serverId] ?? genericTrees(random);
  const now = Date.parse('2026-11-26T12:00:00Z');
  const files = specs.flatMap((spec) => buildTree(random, spec, now));
  treeCache.set(serverId, files);
  return files;
}

// --- Ignore files written from the wizard or the explorer (SDD §6.3.2) ------------------------

const ignoreStore = new Map<string, Map<string, { content: string; mtime: number }>>();

/** A `.arkaignore` (or `.gitignore`) on a simulated server, seen by the browse and the preview. */
export function setMockIgnoreFile(serverId: string, path: string, content: string, mtime: number): void {
  let files = ignoreStore.get(serverId);
  if (!files) {
    files = new Map();
    ignoreStore.set(serverId, files);
  }
  files.set(normalize(path), { content, mtime });
}

// --- SQLite databases (ADR-007): fixed files of the simulated servers --------------------

interface MockSqlite {
  path: string;
  bytes: number;
  tables: TableEntryDto[];
}

const SQLITE_FILES: Record<string, MockSqlite[]> = {
  'srv-web-01': [
    {
      path: '/srv/app/data/app.db',
      bytes: 412 * MB,
      tables: [
        { name: 'events', sizeBytes: 268 * MB, rows: 2_418_300 },
        { name: 'sessions', sizeBytes: 96 * MB, rows: 184_220 },
        { name: 'users', sizeBytes: 31 * MB, rows: 42_910 },
        { name: 'settings', sizeBytes: 64 * 1024, rows: 38 },
      ],
    },
  ],
  'srv-this-mac': [
    {
      path: '/Users/me/Library/Application Support/Notas/notas.sqlite',
      bytes: 38 * MB,
      tables: [
        { name: 'notes', sizeBytes: 29 * MB, rows: 4_120 },
        { name: 'attachments', sizeBytes: 8 * MB, rows: 612 },
        { name: 'tags', sizeBytes: 96 * 1024, rows: 74 },
      ],
    },
  ],
};

function sqliteRecords(serverId: string): FileRecord[] {
  const mtime = Date.parse('2026-11-26T11:58:00Z');
  return (SQLITE_FILES[serverId] ?? []).flatMap((f) => [
    { path: f.path, bytes: f.bytes, mtime },
    // A database being written has its WAL next to it.
    { path: `${f.path}-wal`, bytes: Math.round(f.bytes / 90), mtime },
  ]);
}

/** The tables of a SQLite file of a simulated server (`not_found` if it is not one). */
export function listSqliteTables(serverId: string, path: string): TableEntryDto[] | undefined {
  return (SQLITE_FILES[serverId] ?? []).find((f) => f.path === normalize(path))?.tables;
}

/** The generated tree plus the ignore files. */
function allFiles(serverId: string): FileRecord[] {
  const extra = [...(ignoreStore.get(serverId) ?? new Map<string, { content: string; mtime: number }>())].map(([path, f]) => ({
    path,
    bytes: new TextEncoder().encode(f.content).length,
    mtime: f.mtime,
  }));
  const sqlite = sqliteRecords(serverId);
  return extra.length > 0 || sqlite.length > 0 ? [...filesOf(serverId), ...sqlite, ...extra] : filesOf(serverId);
}

const ISSUE_TEXT: Record<IgnoreIssueCode, string> = {
  empty: 'la regla está vacía',
  trailingBackslash: 'termina en una barra invertida',
  unclosedClass: 'falta el «]» que cierra el «[»',
  doubleSlash: 'tiene dos «/» seguidas',
  tooMany: 'demasiadas reglas',
};

function normalize(path: string): string {
  const p = `/${path}`.replace(/\/+/g, '/');
  return p.length > 1 ? p.replace(/\/$/, '') : p;
}

export function listDirectory(serverId: string, rawPath: string): BrowseResultDto {
  const path = normalize(rawPath || '/');
  const prefix = path === '/' ? '/' : `${path}/`;
  const children = new Map<string, FileEntryDto>();
  for (const f of allFiles(serverId)) {
    if (!f.path.startsWith(prefix)) continue;
    const rest = f.path.slice(prefix.length);
    const slash = rest.indexOf('/');
    const name = slash === -1 ? rest : rest.slice(0, slash);
    const isDir = slash !== -1;
    const entry = children.get(name) ?? {
      name,
      path: `${prefix}${name}`,
      isDir,
      sizeBytes: 0,
      ...(isDir ? { fileCount: 0 } : {}),
      modifiedAt: new Date(f.mtime).toISOString(),
    };
    entry.sizeBytes += f.bytes;
    if (isDir) entry.fileCount = (entry.fileCount ?? 0) + 1;
    if (f.mtime > Date.parse(entry.modifiedAt ?? '')) entry.modifiedAt = new Date(f.mtime).toISOString();
    children.set(name, entry);
  }
  const entries = [...children.values()].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name));
  return { kind: 'directory', path, entries };
}

export interface IgnoreOptions {
  respectArkaignore?: boolean;
  respectGitignore?: boolean;
}

const EXPLAINED_DEPTH = 3;
const EXPLAINED_MAX = 200;

export function previewFiles(
  serverId: string,
  rawRoot: string,
  include: string[],
  exclude: string[],
  options: IgnoreOptions = {},
): FileSelectionPreviewDto {
  const root = normalize(rawRoot || '/');
  const prefix = root === '/' ? '/' : `${root}/`;
  const abs = (rel: string) => (rel ? `${prefix}${rel}` : root);
  // The ignore files under the root: `.gitignore` first, `.arkaignore` wins in its folder.
  const names = [...(options.respectGitignore ? ['.gitignore'] : []), ...(options.respectArkaignore === false ? [] : [ARKAIGNORE])];
  const tree = new Map<string, IgnoreRule[]>();
  const fileOf = new Map<IgnoreRule, string>();
  const ignoreFiles: FileSelectionPreviewDto['ignoreFiles'] = [];
  const ignoreWarnings: IgnoreWarningDto[] = [];
  const stored = [...(ignoreStore.get(serverId) ?? new Map<string, { content: string; mtime: number }>())]
    .filter(([path]) => path.startsWith(prefix))
    .sort(([a], [b]) => a.localeCompare(b));
  for (const name of names) {
    for (const [path, f] of stored) {
      const rel = path.slice(prefix.length);
      const slash = rel.lastIndexOf('/');
      if ((slash === -1 ? rel : rel.slice(slash + 1)) !== name) continue;
      const dir = slash === -1 ? '' : rel.slice(0, slash);
      const parsed = parseIgnore(f.content);
      tree.set(dir, [...(tree.get(dir) ?? []), ...parsed.rules]);
      for (const rule of parsed.rules) fileOf.set(rule, path);
      ignoreFiles.push({ path, dir: abs(dir), rules: parsed.rules.length });
      for (const issue of parsed.issues) {
        ignoreWarnings.push({ file: path, line: issue.line, message: `«${rel}», línea ${issue.line}: regla inválida (${ISSUE_TEXT[issue.code]}); se ignora` });
      }
    }
  }
  ignoreFiles.sort((a, b) => a.path.localeCompare(b.path));
  let files = 0;
  let bytes = 0;
  let totalFiles = 0;
  let totalBytes = 0;
  let ignoredFiles = 0;
  let ignoredBytes = 0;
  const ignoredDirs = new Set<string>();
  const ignored: IgnoredEntryDto[] = [];
  const explain = (path: string, isDir: boolean, sizeBytes: number, rule: IgnoreRule) => {
    if (path.split('/').length <= EXPLAINED_DEPTH && ignored.length < EXPLAINED_MAX) {
      ignored.push({ path, isDir, sizeBytes, file: fileOf.get(rule) ?? '', line: rule.line, pattern: rule.pattern });
    }
  };
  const sample: string[] = [];
  for (const f of allFiles(serverId)) {
    if (!f.path.startsWith(prefix)) continue;
    totalFiles++;
    totalBytes += f.bytes;
    const rel = f.path.slice(prefix.length);
    if (!selectedByGlobs(rel, include, exclude)) continue;
    if (tree.size > 0) {
      // A folder excluded on the way down: not descended (counted once).
      const parts = rel.split('/');
      let pruned = false;
      for (let i = 1; i < parts.length && !pruned; i++) {
        const dir = parts.slice(0, i).join('/');
        if (ignoredDirs.has(dir)) pruned = true;
        else {
          const d = decide(tree, dir, true);
          if (d && !d.rule.negated) {
            ignoredDirs.add(dir);
            explain(dir, true, 0, d.rule);
            pruned = true;
          }
        }
      }
      if (pruned) continue;
      const d = decide(tree, rel, false);
      if (d && !d.rule.negated) {
        ignoredFiles++;
        ignoredBytes += f.bytes;
        explain(rel, false, f.bytes, d.rule);
        continue;
      }
    }
    files++;
    bytes += f.bytes;
    if (sample.length < 6 && files % 97 === 1) sample.push(rel);
  }
  ignored.sort((a, b) => a.path.localeCompare(b.path));
  return {
    files,
    bytes,
    totalFiles,
    totalBytes,
    sample,
    ignoreFiles,
    ignoredFiles,
    ignoredBytes,
    ignoredDirs: ignoredDirs.size,
    ignored,
    ignoreWarnings,
  };
}

/** Breakdown by file type of a selection (side panel treemap). */
export function filesBreakdown(serverId: string, rawRoot: string, include: string[], exclude: string[]): BreakdownItemDto[] {
  const root = normalize(rawRoot || '/');
  const prefix = root === '/' ? '/' : `${root}/`;
  const byExt = new Map<string, BreakdownItemDto>();
  for (const f of filesOf(serverId)) {
    if (!f.path.startsWith(prefix) || !selectedByGlobs(f.path.slice(prefix.length), include, exclude)) continue;
    const ext = f.path.split('.').pop()?.toUpperCase() ?? '—';
    const item = byExt.get(ext) ?? { label: ext, bytes: 0, items: 0 };
    item.bytes += f.bytes;
    item.items = (item.items ?? 0) + 1;
    byExt.set(ext, item);
  }
  return [...byExt.values()].sort((a, b) => b.bytes - a.bytes).slice(0, 8);
}

/** Every file below `root` with its path relative to it (restores: the contents of a version). */
export function filesUnder(serverId: string, rawRoot: string): { rel: string; bytes: number; mtime: number }[] {
  const root = normalize(rawRoot || '/');
  const prefix = root === '/' ? '/' : `${root}/`;
  return filesOf(serverId)
    .filter((f) => f.path.startsWith(prefix))
    .map((f) => ({ rel: f.path.slice(prefix.length), bytes: f.bytes, mtime: f.mtime }));
}
