/**
 * The version index of the mock backend (SDD §12.3): what `index.sqlite` would hold for every
 * simulated version — a realistic file tree (Laravel shop, WordPress blog, a legacy PHP app,
 * photos and video), tables with rows, sizes, DDL and dump fingerprints, views, routines,
 * triggers and events — and the queries on top of it: report, one folder of the tree, search
 * across versions, comparison and the HTML export.
 *
 * Everything is a pure function of the plan, the version's creation time and its id, so the
 * same file has the same fingerprint in consecutive versions until its next (deterministic)
 * change: search finds it in several versions and compare yields added / modified / removed.
 * Versions that predate the index (decided once when the story is built, see
 * `markPreIndexVersions`) and deleted ones have no index, like real versions from before the
 * feature.
 */
import type {
  CompareRequestDto,
  ExportedReportDto,
  FileChange,
  FileDiffDto,
  IndexEntryDto,
  IndexFileDto,
  IndexFileStatus,
  MacModel,
  ReportLogLineDto,
  ReportObjectDto,
  ReportPhaseDto,
  ReportSummaryDto,
  ReportTableDto,
  ReportTreeDto,
  ReportWarningDto,
  RunPhase,
  SearchFilesDto,
  SearchFilesRequestDto,
  SearchGroupDto,
  SearchMatchDto,
  SearchTimelineDto,
  TableDiffDto,
  VersionComparisonDto,
  VersionDto,
  VersionFilesDto,
  VersionReportDto,
} from '../contracts';
import { formatBytes, formatNumber } from '../format';
import { EngineError, type MockEngine } from './engine';
import { globToRegExp } from '../glob';
import { createRandom, hex, type Random } from './random';
import { listTables } from './sources';
import { DAY, HOUR, INDEX_DAYS, MINUTE, markPreIndexVersions, type MockPlan, type MockWorld } from './world';

export { INDEX_DAYS };
export const INDEX_FORMAT_VERSION = 2;
const DEFAULT_LIMIT = 200;
const MAX_LIMIT = 2_000;
const MAX_TIMELINES = 20;

const iso = (ms: number) => new Date(ms).toISOString();

function seedOf(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** A stable 64-hex fingerprint of `text`. */
export function fingerprint(text: string): string {
  return hex(createRandom(seedOf(text)), 64);
}

// ---------------------------------------------------------------------------
// File universes: every file a plan ever had, with when it appears, changes and goes
// ---------------------------------------------------------------------------

interface FileSpec {
  path: string;
  kind: 'file' | 'symlink';
  size: number;
  mode: number;
  owner: string;
  group: string;
  uid: number;
  gid: number;
  /** Changes every `period` ms (absent = never changes). */
  period?: number;
  phase: number;
  /** First and last instant it exists (absent = always / still there). */
  bornAt?: number;
  diesAt?: number;
  /** Fixed modification time of a file that never changes. */
  mtime: number;
  target?: string;
  /** Logs, caches, sessions: what vanishes or changes while being read. */
  volatile?: boolean;
  /** A symlink pointing outside the root (always skipped). */
  outside?: boolean;
}

type Owner = Pick<FileSpec, 'owner' | 'group' | 'uid' | 'gid'>;
const WWW_DATA: Owner = { owner: 'www-data', group: 'www-data', uid: 33, gid: 33 };
const DEPLOY: Owner = { owner: 'deploy', group: 'www-data', uid: 1001, gid: 33 };
const ROOT: Owner = { owner: 'root', group: 'root', uid: 0, gid: 0 };
const NAS: Owner = { owner: 'media', group: 'users', uid: 1026, gid: 100 };

class UniverseBuilder {
  readonly files: FileSpec[] = [];
  constructor(
    private readonly random: Random,
    private readonly now: number,
  ) {}

  /** `changeDays` = typical days between changes; `age` = days since it appeared (absent: always). */
  add(path: string, size: number, opts: Partial<FileSpec> & { changeDays?: number | undefined; age?: number | undefined; goneDays?: number } = {}): void {
    const { changeDays, age, goneDays, ...rest } = opts;
    this.files.push({
      path,
      kind: 'file',
      size: Math.max(0, Math.round(size)),
      mode: 0o644,
      ...DEPLOY,
      phase: Math.floor(this.random() * 30 * DAY),
      mtime: this.now - (60 + this.random() * 500) * DAY,
      ...(changeDays !== undefined ? { period: changeDays * DAY } : {}),
      ...(age !== undefined ? { bornAt: this.now - age * DAY } : {}),
      ...(goneDays !== undefined ? { diesAt: this.now - goneDays * DAY } : {}),
      ...rest,
    });
  }

  link(path: string, target: string, outside = false, owner: Owner = DEPLOY): void {
    this.files.push({ path, kind: 'symlink', size: target.length, mode: 0o777, ...owner, phase: 0, mtime: this.now - 200 * DAY, target, outside });
  }

  between(min: number, max: number): number {
    return min + (max - min) * this.random();
  }
}

function webUniverse(b: UniverseBuilder): void {
  const www = { ...WWW_DATA };
  // Laravel shop.
  b.add('shop/.env', 1_412, { mode: 0o600, ...www, changeDays: 9 });
  b.add('shop/artisan', 1_686, { mode: 0o755 });
  b.add('shop/composer.json', 2_214, { changeDays: 23 });
  b.add('shop/composer.lock', 412_880, { changeDays: 23 });
  b.add('shop/package.json', 1_102, { changeDays: 37 });
  for (const [name, size] of [['app.php', 9_210], ['database.php', 5_840], ['cache.php', 3_312], ['mail.php', 3_990], ['queue.php', 3_120], ['services.php', 1_280]] as const) {
    b.add(`shop/config/${name}`, size, { changeDays: name === 'app.php' ? 19 : undefined });
  }
  for (const name of ['CheckoutController', 'OrderController', 'ProductController', 'CartController', 'Auth/LoginController']) {
    b.add(`shop/app/Http/Controllers/${name}.php`, b.between(2_400, 14_000), { changeDays: b.between(8, 30) });
  }
  b.add('shop/app/Http/Kernel.php', 2_890, { changeDays: 60 });
  b.add('shop/app/Http/Controllers/PromoController.php', 6_120, { age: 11 });
  b.add('shop/app/Http/Controllers/LegacyFeedController.php', 4_410, { goneDays: 3 });
  for (const name of ['Order', 'Product', 'Customer', 'User', 'Payment', 'Coupon']) {
    b.add(`shop/app/Models/${name}.php`, b.between(1_200, 6_400), { changeDays: b.between(20, 70) });
  }
  b.add('shop/routes/web.php', 4_812, { changeDays: 12 });
  b.add('shop/routes/api.php', 2_904, { changeDays: 26 });
  for (const view of ['layouts/app', 'checkout/index', 'checkout/thanks', 'products/show', 'products/index', 'emails/order-shipped']) {
    b.add(`shop/resources/views/${view}.blade.php`, b.between(1_800, 11_000), { changeDays: b.between(10, 45) });
  }
  b.add('shop/resources/css/app.css', 38_204, { changeDays: 14 });
  b.add('shop/resources/js/app.js', 21_660, { changeDays: 14 });
  b.add('shop/public/index.php', 1_710);
  b.add('shop/public/.htaccess', 603);
  b.add('shop/public/robots.txt', 64);
  b.add('shop/public/favicon.ico', 15_086);
  b.add('shop/public/build/manifest.json', 412, { changeDays: 14 });
  b.add('shop/public/build/assets/app.js', 241_880, { changeDays: 14 });
  b.add('shop/public/build/assets/app.css', 61_212, { changeDays: 14 });
  b.add('shop/public/img/logo.svg', 4_810);
  b.add('shop/public/img/hero.webp', 312_400, { changeDays: 33 });
  for (let i = 0; i < 46; i++) {
    const id = 1800 + i * 7;
    b.add(`shop/public/img/products/p-${id}.webp`, b.between(38_000, 420_000), i % 9 === 0 ? { age: b.between(2, 40) } : i % 7 === 5 ? { goneDays: b.between(0.5, 12) } : {});
  }
  b.link('shop/public/storage', '../storage/app/public');
  b.link('shop/public/uploads-old', '/mnt/old-uploads', true);
  b.add('shop/storage/app/public/invoices/.gitignore', 14);
  for (let i = 0; i < 12; i++) b.add(`shop/storage/app/public/invoices/INV-2026-${String(1180 + i).padStart(5, '0')}.pdf`, b.between(42_000, 96_000), { ...www, age: b.between(1, 44) });
  b.add('shop/storage/app/private/oauth-private.key', 3_243, { ...ROOT, mode: 0o600 });
  b.add('shop/storage/framework/sessions/9f1c2a7e04b3', 412, { ...www, volatile: true, changeDays: 1 });
  b.add('shop/storage/framework/sessions/c0de51ab88d2', 388, { ...www, volatile: true, changeDays: 1 });
  b.add('shop/bootstrap/cache/packages.php', 1_840, { ...www, volatile: true, changeDays: 5 });
  b.add('shop/bootstrap/cache/services.php', 18_220, { ...www, volatile: true, changeDays: 5 });
  b.add('shop/bootstrap/app.php', 1_620);
  // Vendor (big and almost frozen).
  b.add('shop/vendor/autoload.php', 771, { changeDays: 23 });
  b.add('shop/vendor/composer/autoload_real.php', 1_740, { changeDays: 23 });
  b.add('shop/vendor/composer/installed.json', 184_220, { changeDays: 23 });
  for (const f of ['Foundation/Application.php', 'Foundation/Http/Kernel.php', 'Database/Eloquent/Model.php', 'Database/Query/Builder.php', 'Routing/Router.php', 'Support/Collection.php', 'Support/Str.php', 'View/Factory.php']) {
    b.add(`shop/vendor/laravel/framework/src/Illuminate/${f}`, b.between(8_000, 140_000), { changeDays: 46 });
  }
  for (const f of ['http-foundation/Request.php', 'http-foundation/Response.php', 'console/Application.php', 'routing/Route.php', 'mailer/Mailer.php']) {
    b.add(`shop/vendor/symfony/${f}`, b.between(6_000, 80_000), { changeDays: 46 });
  }
  for (const f of ['guzzle/src/Client.php', 'psr7/src/Request.php']) b.add(`shop/vendor/guzzlehttp/${f}`, b.between(9_000, 30_000), { changeDays: 90 });
  b.add('shop/vendor/stripe/stripe-php/lib/StripeClient.php', 14_210, { age: 24 });

  // WordPress blog.
  b.add('blog/wp-config.php', 3_402, { mode: 0o640, ...www, changeDays: 2.6 });
  b.add('blog/index.php', 405);
  b.add('blog/.htaccess', 523, { changeDays: 70 });
  b.add('blog/wp-login.php', 51_210, { changeDays: 34 });
  b.add('blog/xmlrpc.php', 3_246, { changeDays: 34 });
  b.add('blog/wp-cron.php', 5_490, { changeDays: 34 });
  for (const f of ['version.php', 'functions.php', 'class-wp-query.php', 'post.php', 'formatting.php', 'plugin.php']) {
    b.add(`blog/wp-includes/${f}`, b.between(1_000, 280_000), { changeDays: 34 });
  }
  for (const f of ['style.css', 'functions.php', 'header.php', 'footer.php', 'single.php', 'index.php', 'screenshot.png']) {
    b.add(`blog/wp-content/themes/arka/${f}`, f === 'screenshot.png' ? 412_000 : b.between(800, 18_000), { changeDays: f === 'style.css' ? 9 : b.between(20, 60) });
  }
  b.add('blog/wp-content/plugins/woocommerce/woocommerce.php', 2_120, { changeDays: 21 });
  b.add('blog/wp-content/plugins/akismet/akismet.php', 2_610, { changeDays: 50 });
  b.add('blog/wp-content/plugins/wordfence/wordfence.php', 3_880, { age: 30 });
  b.add('blog/wp-content/plugins/hello-dolly/hello.php', 2_578, { goneDays: 4 });
  b.add('blog/wp-content/object-cache.php', 9_840, { ...www, volatile: true, changeDays: 2 });
  for (const [month, count, oldest] of [['10', 18, 57], ['11', 26, 26]] as const) {
    for (let i = 0; i < count; i++) {
      const name = `IMG_${String(4200 + i * 3 + (month === '11' ? 300 : 0)).padStart(4, '0')}`;
      b.add(`blog/wp-content/uploads/2026/${month}/${name}.jpg`, b.between(180_000, 2_600_000), { ...www, age: b.between(1, oldest) });
      if (i % 3 === 0) b.add(`blog/wp-content/uploads/2026/${month}/${name}-300x200.jpg`, b.between(14_000, 40_000), { ...www, age: b.between(1, oldest) });
    }
  }
}

function legacyUniverse(b: UniverseBuilder): void {
  b.add('config.php', 2_840, { mode: 0o640, changeDays: 31 });
  b.add('index.php', 1_904, { changeDays: 90 });
  b.add('.htaccess', 812);
  for (const f of ['db.php', 'auth.php', 'cart.php', 'mailer.php', 'helpers.php', 'invoice.php', 'report.php']) b.add(`src/${f}`, b.between(2_000, 28_000), { changeDays: b.between(25, 120) });
  for (const f of ['header', 'footer', 'home', 'product', 'checkout', 'account']) b.add(`templates/${f}.tpl`, b.between(900, 9_000), { changeDays: b.between(30, 120) });
  for (let i = 0; i < 24; i++) b.add(`public/assets/img/banner-${i + 1}.gif`, b.between(12_000, 180_000));
  b.add('public/assets/legacy.js', 88_120, { changeDays: 75 });
  b.add('public/assets/legacy.css', 31_400, { changeDays: 75 });
  b.add('data/exports/clientes.csv', 2_400_000, { changeDays: 7 });
  b.add('tmp/session.lock', 0, { volatile: true, changeDays: 1, ...WWW_DATA });
  b.link('public/uploads', '/srv/shared/uploads', true);
}

function mediaUniverse(b: UniverseBuilder): void {
  for (let i = 0; i < 14; i++) b.add(`video/2026/clip-${String(i + 1).padStart(2, '0')}.mov`, b.between(400e6, 2.8e9), { ...NAS, age: b.between(1, 80) });
  for (let i = 0; i < 6; i++) b.add(`video/2025/reel-${i + 1}.mp4`, b.between(200e6, 1.2e9), NAS);
  for (const [month, n, oldest] of [['2026-11', 48, 26], ['2026-10', 40, 57]] as const) {
    for (let i = 0; i < n; i++) b.add(`raw/${month}/DSC_${String(3100 + i * 2 + (month === '2026-11' ? 500 : 0)).padStart(4, '0')}.NEF`, b.between(24e6, 52e6), { ...NAS, age: b.between(1, oldest) });
  }
  for (let i = 0; i < 12; i++) b.add(`audio/podcast/ep-${String(i + 40).padStart(3, '0')}.wav`, b.between(180e6, 640e6), { ...NAS, age: i > 8 ? b.between(2, 30) : undefined });
  b.add('audio/podcast/notes.md', 8_120, { ...NAS, changeDays: 6 });
  b.add('.DS_Store', 6_148, { ...NAS, volatile: true, changeDays: 3 });
  b.add('raw/2026-10/DSC_3099.NEF.tmp', 12e6, { ...NAS, goneDays: 40, volatile: true });
  b.link('latest', 'raw/2026-11', false, NAS);
}

function mailUniverse(b: UniverseBuilder): void {
  for (const user of ['info', 'ventas', 'soporte', 'ana']) {
    for (let i = 0; i < 20; i++) b.add(`vmail/example.com/${user}/cur/${1764000000 + i * 3917}.M${i}P${user.length}.mail:2,S`, b.between(3_000, 900_000), { owner: 'vmail', group: 'vmail', uid: 5000, gid: 5000, mode: 0o600, age: b.between(1, 70) });
    b.add(`vmail/example.com/${user}/dovecot.index`, b.between(20_000, 90_000), { owner: 'vmail', group: 'vmail', uid: 5000, gid: 5000, mode: 0o600, changeDays: 1, volatile: true });
  }
  b.add('sieve/default.sieve', 412, { changeDays: 40 });
}

const universeCache = new Map<string, FileSpec[]>();

function universeOf(plan: MockPlan, now: number): FileSpec[] {
  const key = plan.resource.id;
  const hit = universeCache.get(key);
  if (hit) return hit;
  const b = new UniverseBuilder(createRandom(seedOf(`${key}:index`)), now);
  const root = plan.source.kind === 'files' ? plan.source.root : '';
  if (root.includes('media')) mediaUniverse(b);
  else if (root.includes('legacy')) legacyUniverse(b);
  else if (root.includes('mail')) mailUniverse(b);
  else webUniverse(b);
  universeCache.set(key, b.files);
  return b.files;
}

/** The revision of a file at instant `t` (0 when it never changes). */
function revisionAt(spec: FileSpec, t: number): number {
  return spec.period ? Math.floor((t + spec.phase) / spec.period) : 0;
}

function exists(spec: FileSpec, t: number): boolean {
  return (spec.bornAt === undefined || spec.bornAt <= t) && (spec.diesAt === undefined || t < spec.diesAt);
}

// ---------------------------------------------------------------------------
// Database universes
// ---------------------------------------------------------------------------

/** Tables that barely change (their dump fingerprint moves every few weeks). */
const COLD = new Set(['currencies', 'tax_rates', 'migrations', 'settings', 'roles', 'permissions', 'warehouses', 'suppliers', 'categories', 'feature_flags', 'pages', 'plans']);

interface TableSpec { name: string; kind: 'table' | 'view'; rows: number; bytes: number; bornAt?: number; diesAt?: number }

function tablesOf(plan: MockPlan, now: number): TableSpec[] {
  if (plan.source.kind !== 'database') return [];
  const base = listTables(plan.resource.serverId, plan.source.database) ?? [];
  const out: TableSpec[] = base.map((t) => ({ name: t.name, kind: 'table', rows: t.rows ?? 0, bytes: t.sizeBytes }));
  out.push({ name: `import_${plan.source.database}_2026`, kind: 'table', rows: 18_400, bytes: 6.2e6, bornAt: now - 9 * DAY });
  out.push({ name: 'legacy_settings', kind: 'table', rows: 212, bytes: 98_304, diesAt: now - 20 * DAY });
  return out;
}

function tableAt(spec: TableSpec, t: number, now: number): { rows: number; bytes: number; rev: string } {
  const ageDays = Math.max(0, (now - t) / DAY);
  if (COLD.has(spec.name) || spec.name === 'legacy_settings') {
    const rev = Math.floor((t + (seedOf(spec.name) % 20) * DAY) / (20 * DAY));
    return { rows: spec.rows, bytes: spec.bytes, rev: `${rev}` };
  }
  const factor = Math.max(0.5, 1 - 0.0028 * ageDays);
  return { rows: Math.round(spec.rows * factor), bytes: Math.round(spec.bytes * factor), rev: `${Math.floor(t / MINUTE)}` };
}

const COLUMNS: Record<string, string[]> = {
  orders: ['`customer_id` bigint unsigned NOT NULL', '`status` enum(\'pending\',\'paid\',\'shipped\',\'cancelled\') NOT NULL', '`total_cents` int unsigned NOT NULL', '`currency` char(3) NOT NULL DEFAULT \'EUR\''],
  order_items: ['`order_id` bigint unsigned NOT NULL', '`product_id` bigint unsigned NOT NULL', '`quantity` smallint unsigned NOT NULL', '`price_cents` int unsigned NOT NULL'],
  customers: ['`email` varchar(191) NOT NULL', '`name` varchar(120) NOT NULL', '`phone` varchar(32) DEFAULT NULL', '`marketing_opt_in` tinyint(1) NOT NULL DEFAULT 0'],
  products: ['`sku` varchar(64) NOT NULL', '`name` varchar(191) NOT NULL', '`price_cents` int unsigned NOT NULL', '`stock` int NOT NULL DEFAULT 0'],
  sessions: ['`user_id` bigint unsigned DEFAULT NULL', '`ip_address` varchar(45) DEFAULT NULL', '`payload` longtext NOT NULL', '`last_activity` int NOT NULL'],
  payments: ['`order_id` bigint unsigned NOT NULL', '`provider` varchar(32) NOT NULL', '`amount_cents` int unsigned NOT NULL', '`reference` varchar(120) NOT NULL'],
  audit_log: ['`actor_id` bigint unsigned DEFAULT NULL', '`action` varchar(64) NOT NULL', '`subject` varchar(191) NOT NULL', '`changes` json DEFAULT NULL'],
  events: ['`type` varchar(64) NOT NULL', '`payload` json NOT NULL', '`processed_at` timestamp NULL DEFAULT NULL'],
  tokens: ['`user_id` bigint unsigned NOT NULL', '`token` char(64) NOT NULL', '`expires_at` timestamp NOT NULL'],
  users: ['`email` varchar(191) NOT NULL', '`password` varchar(255) NOT NULL', '`remember_token` varchar(100) DEFAULT NULL'],
  contacts: ['`company_id` bigint unsigned DEFAULT NULL', '`email` varchar(191) NOT NULL', '`full_name` varchar(160) NOT NULL', '`owner_id` bigint unsigned NOT NULL'],
  deals: ['`contact_id` bigint unsigned NOT NULL', '`stage` varchar(32) NOT NULL', '`amount_cents` bigint unsigned NOT NULL', '`closed_at` date DEFAULT NULL'],
  notes: ['`contact_id` bigint unsigned NOT NULL', '`body` text NOT NULL', '`author_id` bigint unsigned NOT NULL'],
};

function createSql(name: string): string {
  const cols = COLUMNS[name] ?? ['`name` varchar(191) NOT NULL', '`data` json DEFAULT NULL'];
  const fk = cols.find((c) => /_id` bigint/.test(c))?.match(/`(\w+_id)`/)?.[1];
  return [
    `CREATE TABLE \`${name}\` (`,
    '  `id` bigint unsigned NOT NULL AUTO_INCREMENT,',
    ...cols.map((c) => `  ${c},`),
    '  `created_at` timestamp NULL DEFAULT NULL,',
    '  `updated_at` timestamp NULL DEFAULT NULL,',
    '  PRIMARY KEY (`id`),',
    ...(fk ? [`  KEY \`${name}_${fk}_index\` (\`${fk}\`),`] : []),
    `  KEY \`${name}_created_at_index\` (\`created_at\`)`,
    ') ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;',
  ].join('\n');
}

function objectsOf(database: string, first: string): ReportObjectDto[] {
  const definer = `${database}_app@%`;
  const obj = (kind: string, name: string): ReportObjectDto => ({ kind, name, definitionSha256: fingerprint(`${database}:${kind}:${name}`), definer });
  return [
    obj('view', 'v_daily_totals'),
    obj('view', 'v_active_customers'),
    obj('procedure', 'sp_close_day'),
    obj('function', 'fn_round_vat'),
    obj('trigger', `trg_${first}_audit`),
    obj('event', 'ev_purge_sessions'),
  ];
}

// ---------------------------------------------------------------------------
// The index
// ---------------------------------------------------------------------------

interface Located {
  plan: MockPlan;
  version: VersionDto;
  at: number;
  indexed: boolean;
}

const MODEL_LABEL: Record<MacModel, string> = {
  'mac-mini': 'Mac mini',
  macbook: 'MacBook Pro',
  imac: 'iMac',
  'mac-studio': 'Mac Studio',
  'mac-pro': 'Mac Pro',
  'windows-pc': 'PC',
  other: 'Mac',
};

const PHASES: readonly (readonly [RunPhase, number])[] = [
  ['preparing', 0.05],
  ['extracting', 0.5],
  ['compressing', 0.26],
  ['verifying', 0.1],
  ['storing', 0.03],
  ['cataloging', 0.02],
  ['retention', 0.02],
  ['cleanup', 0.02],
];

const STATUS_CYCLE: readonly IndexFileStatus[] = ['changed', 'vanished', 'unreadable'];

const ext = (path: string) => {
  const name = path.slice(path.lastIndexOf('/') + 1);
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(dot).toLowerCase() : '';
};

export class MockVersionIndex {
  private readonly snapshots = new Map<string, IndexFileDto[]>();
  /** The versions without an index (fixed when the story was built). */
  private readonly unindexed: Set<string>;

  constructor(
    private readonly world: MockWorld,
    private readonly engine: MockEngine,
  ) {
    if (!world.unindexedVersions) markPreIndexVersions(world, world.bootedAt);
    this.unindexed = new Set(world.unindexedVersions);
  }

  // --- Queries -------------------------------------------------------------------------------

  report(versionId: string, now: number): VersionReportDto {
    const loc = this.locate(versionId);
    const summary = this.summary(loc);
    const dedup = loc.version.dedup ? { dedup: loc.version.dedup } : {};
    if (!loc.indexed) return { hasIndex: false, summary, phases: [], tables: [], objects: [], warnings: [], log: [], ...dedup };
    const { plan } = loc;
    const server = this.world.servers.find((s) => s.id === plan.resource.serverId);
    const group = server?.groupId ? this.world.groups.find((g) => g.id === server.groupId) : undefined;
    const access = plan.source.access;
    const serverVersion = access === 'mysql' || access === 'sftp' || access === 'local' ? server?.versions[access] : undefined;
    const { phases, log } = this.runOf(loc, now);
    const tables = this.tables(loc);
    const files = this.snapshot(loc);
    const warnings = this.warnings(loc, files);
    return structuredClone({
      ...dedup,
      hasIndex: true,
      formatVersion: INDEX_FORMAT_VERSION,
      summary: { ...summary, warnings: Math.max(summary.warnings, warnings.length) },
      host: { name: this.world.local.hostName, os: 'macOS', osVersion: '26.1', model: MODEL_LABEL[this.world.local.model] },
      ...(server
        ? {
            server: {
              name: server.name,
              host: server.host,
              ...(group ? { groupName: group.name } : {}),
              accessKind: access,
              ...(serverVersion ? { serverVersion } : {}),
              latencyMs: 2 + (seedOf(server.id) % 38),
            },
          }
        : {}),
      plan: {
        name: plan.name,
        sourceJson: JSON.stringify(plan.source, null, 2),
        scheduleJson: JSON.stringify(plan.schedule, null, 2),
        retentionJson: JSON.stringify(plan.retention, null, 2),
        optionsJson: JSON.stringify(plan.options, null, 2),
      },
      phases,
      tables,
      objects: plan.source.kind === 'database' ? objectsOf(plan.source.database, tables[0]?.name ?? 'orders') : [],
      warnings,
      log: [...log, ...warnings.map((w): ReportLogLineDto => ({ at: w.at, level: 'warn', message: w.message }))].sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0)),
      ...(plan.source.kind === 'files' ? { tree: this.treeStats(loc, files) } : {}),
      // The web root keeps an `.arkaignore` (SDD §6.3.2).
      ...(plan.source.kind === 'files' && plan.source.root === '/var/www'
        ? {
            ignore: {
              files: [{ path: '.arkaignore', sha256: '3f1c9b0e7d2a54c8b6e9f01a2d3c4b5a6e7f8091a2b3c4d5e6f708192a3b4c5d', rules: ['vendor/', 'shop/storage/framework/', '*.tmp'] }],
              ignoredFiles: 1240,
              ignoredBytes: 3_400_000_000,
              ignoredDirs: 3,
            },
          }
        : {}),
    });
  }

  files(versionId: string, dir: string | undefined): VersionFilesDto {
    const loc = this.locate(versionId);
    const folder = (dir ?? '').replace(/^\/+|\/+$/g, '');
    if (!loc.indexed) return { versionId, hasIndex: false, dir: folder, entries: [] };
    const prefix = folder ? `${folder}/` : '';
    const children = new Map<string, IndexEntryDto>();
    for (const f of this.snapshot(loc)) {
      if (!f.path.startsWith(prefix)) continue;
      const rest = f.path.slice(prefix.length);
      const slash = rest.indexOf('/');
      if (slash === -1) {
        children.set(rest, { name: rest, path: f.path, isDir: false, size: f.size, files: 1, file: f });
        continue;
      }
      const name = rest.slice(0, slash);
      const path = `${prefix}${name}`;
      const entry = children.get(name) ?? {
        name,
        path,
        isDir: true,
        size: 0,
        files: 0,
        file: { path, kind: 'dir' as const, size: 0, mode: 0o755, uid: f.uid, gid: f.gid, owner: f.owner, group: f.group, mtime: f.mtime, status: 'stored' as const },
      };
      entry.size += f.size;
      entry.files += 1;
      if (entry.file && f.mtime && (!entry.file.mtime || f.mtime > entry.file.mtime)) entry.file.mtime = f.mtime;
      children.set(name, entry);
    }
    if (folder && children.size === 0) throw new EngineError('not_found');
    return structuredClone({
      versionId,
      hasIndex: true,
      dir: folder,
      entries: [...children.values()].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name)),
    });
  }

  search(req: SearchFilesRequestDto): SearchFilesDto {
    const glob = req.glob?.trim();
    const query = req.query?.trim().toLowerCase();
    const empty: SearchFilesDto = { groups: [], timelines: [], totalMatches: 0, truncated: false, versionsScanned: 0, versionsWithoutIndex: 0 };
    if (!glob && !query) return empty;
    const re = glob ? globToRegExp(glob) : null;
    const matches = (path: string) => (re ? re.test(path) : path.toLowerCase().includes(query ?? ''));
    const limit = Math.min(MAX_LIMIT, Math.max(1, req.limit ?? DEFAULT_LIMIT));
    const from = req.from ? Date.parse(req.from) : -Infinity;
    const to = req.to ? Date.parse(req.to) : Infinity;

    let scanned = 0;
    let withoutIndex = 0;
    const groups: SearchGroupDto[] = [];
    const timelines = new Map<string, SearchTimelineDto>();
    for (const plan of this.allPlans()) {
      if (plan.source.kind !== 'files') continue;
      if (req.planId && plan.resource.id !== req.planId) continue;
      if (req.serverId && plan.resource.serverId !== req.serverId) continue;
      const last = new Map<string, string | undefined>();
      for (const loc of this.timeline(plan)) {
        if (loc.version.status === 'deleted' || loc.at < from || loc.at >= to) continue;
        if (!loc.indexed) {
          withoutIndex++;
          continue;
        }
        scanned++;
        const found: SearchMatchDto[] = [];
        for (const f of this.snapshot(loc)) {
          if (f.kind === 'dir' || !matches(f.path)) continue;
          const seen = last.has(f.path);
          const changed = !seen || last.get(f.path) !== f.sha256;
          last.set(f.path, f.sha256);
          found.push({ path: f.path, size: f.size, ...(f.sha256 ? { sha256: f.sha256 } : {}), ...(f.mtime ? { mtime: f.mtime } : {}), status: f.status, changed });
          const tl = timelines.get(f.path) ?? { path: f.path, points: [], changes: 0 };
          tl.points.push({ versionId: loc.version.id, createdAt: loc.version.createdAt, ...(f.sha256 ? { sha256: f.sha256 } : {}), size: f.size, changed });
          if (changed && seen) tl.changes++;
          timelines.set(f.path, tl);
        }
        if (found.length > 0) {
          groups.push({
            versionId: loc.version.id,
            planId: plan.resource.id,
            planName: plan.name,
            serverName: loc.version.serverName,
            createdAt: loc.version.createdAt,
            matches: found.sort((a, b) => a.path.localeCompare(b.path)),
          });
        }
      }
    }
    groups.sort((a, b) => (a.createdAt < b.createdAt ? 1 : a.createdAt > b.createdAt ? -1 : 0));
    const total = groups.reduce((s, g) => s + g.matches.length, 0);
    const kept: SearchGroupDto[] = [];
    let room = limit;
    for (const g of groups) {
      if (room <= 0) break;
      kept.push(g.matches.length <= room ? g : { ...g, matches: g.matches.slice(0, room) });
      room -= g.matches.length;
    }
    return structuredClone({
      groups: kept,
      timelines: [...timelines.values()].sort((a, b) => b.changes - a.changes || a.path.localeCompare(b.path)).slice(0, MAX_TIMELINES),
      totalMatches: Math.min(total, limit),
      truncated: total > limit,
      versionsScanned: scanned,
      versionsWithoutIndex: withoutIndex,
    });
  }

  compare(req: CompareRequestDto): VersionComparisonDto {
    let a = this.locate(req.a);
    let b = this.locate(req.b);
    if (a.at > b.at) [a, b] = [b, a];
    const side = (l: Located) => ({ versionId: l.version.id, createdAt: l.version.createdAt, planName: l.plan.name, hasIndex: l.indexed });
    const comparable = a.indexed && b.indexed;
    const base: VersionComparisonDto = {
      a: side(a),
      b: side(b),
      comparable,
      added: 0,
      removed: 0,
      modified: 0,
      unchanged: 0,
      addedBytes: 0,
      removedBytes: 0,
      files: { items: [], total: 0, offset: Math.max(0, req.page.offset) },
      tables: [],
    };
    if (!comparable) return base;
    const left = new Map(this.snapshot(a).filter((f) => f.kind !== 'dir').map((f) => [f.path, f]));
    const right = new Map(this.snapshot(b).filter((f) => f.kind !== 'dir').map((f) => [f.path, f]));
    const diffs: FileDiffDto[] = [];
    for (const [path, fb] of right) {
      const fa = left.get(path);
      if (!fa) {
        base.added++;
        base.addedBytes += fb.size;
        diffs.push({ path, change: 'added', sizeB: fb.size, ...opt('sha256B', fb.sha256), ...opt('mtimeB', fb.mtime) });
      } else if (fa.sha256 !== fb.sha256 || fa.size !== fb.size) {
        base.modified++;
        diffs.push({
          path,
          change: 'modified',
          sizeA: fa.size,
          sizeB: fb.size,
          ...opt('sha256A', fa.sha256),
          ...opt('sha256B', fb.sha256),
          ...opt('mtimeA', fa.mtime),
          ...opt('mtimeB', fb.mtime),
        });
      } else base.unchanged++;
    }
    for (const [path, fa] of left) {
      if (right.has(path)) continue;
      base.removed++;
      base.removedBytes += fa.size;
      diffs.push({ path, change: 'removed', sizeA: fa.size, ...opt('sha256A', fa.sha256), ...opt('mtimeA', fa.mtime) });
    }
    const list = diffs.filter((d) => !req.change || d.change === req.change).sort((x, y) => x.path.localeCompare(y.path));
    const offset = Math.max(0, req.page.offset);
    base.files = { items: list.slice(offset, offset + Math.max(0, req.page.limit)), total: list.length, offset };
    base.tables = this.tableDiffs(a, b);
    return structuredClone(base);
  }

  exportHtml(versionId: string, now: number): ExportedReportDto {
    const report = this.report(versionId, now);
    const s = report.summary;
    const stamp = s.file.replace(/^.*\//, '').replace(/\.zip$/, '');
    const slug = s.planName.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
    return { fileName: `informe-${slug}-${stamp}.html`, html: reportHtml(report) };
  }

  // --- Internals -----------------------------------------------------------------------------

  private allPlans(): MockPlan[] {
    return [...this.world.plans, ...this.world.deletedPlans];
  }

  /**
   * Files of a version that changed, vanished or could not be read: the version's warnings,
   * or (the seeded history has none) 0–2 picked from its id, like a busy web server.
   */
  private flaggedCount(loc: Located): number {
    return loc.version.warnings > 0 ? loc.version.warnings : seedOf(`${loc.version.id}:flags`) % 3;
  }

  private indexedAt(v: VersionDto): boolean {
    return v.status !== 'deleted' && !this.unindexed.has(v.id);
  }

  private locate(versionId: string): Located {
    for (const plan of this.allPlans()) {
      const version = plan.versions.find((v) => v.id === versionId);
      if (version) return { plan, version, at: Date.parse(version.createdAt), indexed: this.indexedAt(version) };
    }
    throw new EngineError('version_not_found');
  }

  /** Every version of a plan, oldest first. */
  private timeline(plan: MockPlan): Located[] {
    return plan.versions
      .map((version) => ({ plan, version, at: Date.parse(version.createdAt), indexed: this.indexedAt(version) }))
      .sort((x, y) => x.at - y.at);
  }

  private summary(loc: Located): ReportSummaryDto {
    const { plan, version: v } = loc;
    const run = this.world.runs.find((r) => r.versionId === v.id);
    const options = plan.options;
    return {
      versionId: v.id,
      runId: run?.runId ?? v.runId ?? '',
      planId: v.planId,
      planName: v.planName,
      serverId: v.serverId,
      serverName: v.serverName,
      kind: v.kind,
      status: v.status,
      createdAt: v.createdAt,
      finishedAt: iso(loc.at + v.durationMs),
      trigger: v.trigger,
      file: v.file,
      appVersion: '0.1.0',
      compression: `${options.method === 'zstd' ? 'zstd' : 'deflate'}-${options.compressionLevel}`,
      originalBytes: v.originalSize,
      storedBytes: v.storedSize,
      sha256: v.sha256,
      ...(loc.indexed ? { sha256OfContent: fingerprint(`${v.id}:content`) } : {}),
      contents: v.contents,
      warnings: v.warnings,
      durationMs: v.durationMs,
    };
  }

  private runOf(loc: Located, now: number): { phases: ReportPhaseDto[]; log: ReportLogLineDto[] } {
    const run = this.world.runs.find((r) => r.versionId === loc.version.id);
    if (run) {
      const detail = this.engine.runDetail(run.runId, now);
      return {
        phases: detail.phases.map((p) => {
          const start = Date.parse(p.startedAt);
          return {
            phase: p.phase,
            attempt: run.attempt,
            startedAt: p.startedAt,
            finishedAt: iso(start + p.durationMs),
            durationMs: p.durationMs,
            bytes: p.bytes ?? 0,
            items: p.items ?? 0,
            outcome: p.outcome,
          };
        }),
        log: detail.log.filter((l) => l.level !== 'debug').map((l) => ({ at: l.ts, level: l.level === 'debug' ? 'info' : l.level, message: l.message })),
      };
    }
    // Seeded history without a stored run: the phases follow the usual shares.
    const total = loc.version.durationMs;
    let t = loc.at;
    const phases = PHASES.map(([phase, share]) => {
      const durationMs = Math.round(total * share);
      const out: ReportPhaseDto = {
        phase,
        attempt: 1,
        startedAt: iso(t),
        finishedAt: iso(t + durationMs),
        durationMs,
        bytes: phase === 'extracting' ? loc.version.originalSize : phase === 'compressing' || phase === 'storing' ? loc.version.storedSize : 0,
        items: 0,
        outcome: 'succeeded',
      };
      t += durationMs;
      return out;
    });
    const log: ReportLogLineDto[] = [
      { at: iso(loc.at), level: 'info', message: `Inicio de la copia (${loc.version.trigger}) · intento 1` },
      { at: iso(loc.at + total * 0.05), level: 'info', message: `${sourceOf(loc).kind === 'database' ? 'Volcando' : 'Listando'} ${sourceOf(loc).title}` },
      { at: iso(loc.at + total * 0.6), level: 'info', message: `Comprimido: ${formatBytes(loc.version.originalSize, 'es')} → ${formatBytes(loc.version.storedSize, 'es')}` },
      { at: iso(loc.at + total), level: 'info', message: `Versión registrada: ${loc.version.file}` },
    ];
    return { phases, log };
  }

  /** The files of a version (with the per-version statuses), cached by version id. */
  private snapshot(loc: Located): IndexFileDto[] {
    if (loc.plan.source.kind !== 'files' || !loc.indexed) return [];
    const hit = this.snapshots.get(loc.version.id);
    if (hit) return hit;
    const local = loc.plan.source.access === 'local';
    const specs = universeOf(loc.plan, this.world.bootedAt).filter((s) => exists(s, loc.at));
    // Warnings of this version: volatile files that changed, vanished or could not be read.
    const volatile = specs.filter((s) => s.volatile || s.mode === 0o600);
    const r = createRandom(seedOf(`${loc.version.id}:warn`));
    const flagged = new Map<string, IndexFileStatus>();
    for (let i = 0; i < this.flaggedCount(loc) && volatile.length > 0; i++) {
      const spec = volatile[Math.floor(r() * volatile.length)];
      if (!spec || flagged.has(spec.path)) continue;
      flagged.set(spec.path, spec.mode === 0o600 && spec.owner === 'root' ? 'unreadable' : (STATUS_CYCLE[Math.floor(r() * 2)] ?? 'changed'));
    }
    const out: IndexFileDto[] = specs.map((s) => {
      const rev = revisionAt(s, loc.at);
      const key = `${loc.plan.resource.id}:${s.path}#${rev}`;
      const jitter = ((seedOf(key) % 2001) - 1000) / 1000;
      const size = s.kind === 'symlink' ? s.size : Math.max(0, Math.round(s.size * (1 + (s.period ? 0.04 * jitter : 0))));
      const changedAt = s.period ? Math.max(s.bornAt ?? -Infinity, rev * s.period - s.phase) : (s.bornAt ?? s.mtime);
      const mtime = Math.min(loc.at - MINUTE, changedAt + (seedOf(key) % 50) * MINUTE);
      const born = s.bornAt ?? s.mtime - 30 * DAY;
      const status: IndexFileStatus = s.outside ? 'skipped' : (flagged.get(s.path) ?? 'stored');
      const readable = status === 'stored' || status === 'changed';
      const note =
        status === 'skipped'
          ? 'Enlace simbólico fuera de la raíz (follow_symlinks = false)'
          : status === 'vanished'
            ? 'Desapareció entre el listado y la lectura'
            : status === 'unreadable'
              ? 'Permiso denegado (EACCES)'
              : status === 'changed'
                ? 'Cambió mientras se leía; se guardó el contenido leído'
                : undefined;
      return {
        path: s.path,
        kind: s.kind,
        size,
        mode: s.mode,
        uid: s.uid,
        gid: s.gid,
        owner: s.owner,
        group: s.group,
        mtime: iso(mtime),
        ...(local ? { ctime: iso(mtime + 2_000), btime: iso(Math.min(born, mtime)) } : {}),
        atime: iso(loc.at - (seedOf(`${key}:a`) % 72) * HOUR),
        ...(s.target ? { symlinkTarget: s.target } : {}),
        ...(readable && s.kind === 'file' ? { sha256: fingerprint(key), storedSize: Math.round(size * (ext(s.path).match(/jpg|webp|png|mov|mp4|nef|gif|pdf/) ? 0.98 : 0.31)) } : {}),
        status,
        ...(note ? { note } : {}),
      };
    });
    out.sort((x, y) => x.path.localeCompare(y.path));
    this.snapshots.set(loc.version.id, out);
    return out;
  }

  private tables(loc: Located): ReportTableDto[] {
    if (loc.plan.source.kind !== 'database' || !loc.indexed) return [];
    const now = this.world.bootedAt;
    const structureOnly = new Set(loc.plan.source.selection.structureOnly);
    return tablesOf(loc.plan, now)
      .filter((t) => (t.bornAt === undefined || t.bornAt <= loc.at) && (t.diesAt === undefined || loc.at < t.diesAt))
      .map((spec) => {
        const at = tableAt(spec, loc.at, now);
        const only = structureOnly.has(spec.name);
        const sql = createSql(spec.name);
        return {
          name: spec.name,
          kind: spec.kind,
          engine: 'InnoDB',
          collation: 'utf8mb4_0900_ai_ci',
          rows: at.rows,
          dataBytes: Math.round(at.bytes * 0.74),
          indexBytes: Math.round(at.bytes * 0.26),
          dumpBytes: only ? sql.length : Math.round(at.bytes * 0.82),
          dumpSha256: fingerprint(`${loc.plan.resource.id}:${spec.name}#${only ? 'ddl' : at.rev}`),
          createSql: sql,
        };
      });
  }

  private tableDiffs(a: Located, b: Located): TableDiffDto[] {
    const left = new Map(this.tables(a).map((t) => [t.name, t]));
    const right = new Map(this.tables(b).map((t) => [t.name, t]));
    const out: TableDiffDto[] = [];
    for (const [name, tb] of right) {
      const ta = left.get(name);
      if (!ta) {
        out.push({ name, change: 'added', ...opt('rowsB', tb.rows), contentChanged: true });
        continue;
      }
      const contentChanged = ta.dumpSha256 !== tb.dumpSha256;
      const change: FileChange | undefined = contentChanged || ta.rows !== tb.rows ? 'modified' : undefined;
      out.push({ name, ...(change ? { change } : {}), ...opt('rowsA', ta.rows), ...opt('rowsB', tb.rows), contentChanged });
    }
    for (const [name, ta] of left) if (!right.has(name)) out.push({ name, change: 'removed', ...opt('rowsA', ta.rows), contentChanged: true });
    return out.sort((x, y) => x.name.localeCompare(y.name));
  }

  private warnings(loc: Located, files: IndexFileDto[]): ReportWarningDto[] {
    const end = loc.at + loc.version.durationMs;
    const out: ReportWarningDto[] = files
      .filter((f) => f.status === 'changed' || f.status === 'vanished' || f.status === 'unreadable')
      .map((f, i) => ({
        at: iso(loc.at + loc.version.durationMs * (0.2 + 0.05 * i)),
        code: f.status === 'changed' ? 'file_changed' : f.status === 'vanished' ? 'file_vanished' : 'file_unreadable',
        path: f.path,
        message:
          f.status === 'changed'
            ? `${f.path} cambió mientras se leía`
            : f.status === 'vanished'
              ? `${f.path} desapareció antes de leerlo`
              : `${f.path}: permiso denegado`,
      }));
    const generic = [
      { code: 'slow_link', message: 'Conexión lenta: menos de 2 MB/s durante más de un minuto' },
      { code: 'structure_only', message: 'Tabla `sessions` volcada solo con su estructura' },
      { code: 'lock_wait', message: 'Espera de bloqueo de 4 s en `orders` (transacción consistente)' },
    ];
    for (let i = 0; out.length < loc.version.warnings; i++) {
      const g = generic[i % generic.length];
      if (!g) break;
      out.push({ at: iso(loc.at + (end - loc.at) * (0.3 + 0.1 * i)), code: g.code, message: g.message });
    }
    return out;
  }

  private treeStats(loc: Located, files: IndexFileDto[]): ReportTreeDto {
    const dirs = new Set<string>();
    const byExt = new Map<string, { label: string; bytes: number; items: number }>();
    const byStatus = new Map<IndexFileStatus, number>();
    let bytes = 0;
    let count = 0;
    let symlinks = 0;
    for (const f of files) {
      const parts = f.path.split('/');
      for (let i = 1; i < parts.length; i++) dirs.add(parts.slice(0, i).join('/'));
      byStatus.set(f.status, (byStatus.get(f.status) ?? 0) + 1);
      if (f.kind === 'symlink') {
        symlinks++;
        continue;
      }
      count++;
      bytes += f.size;
      const label = ext(f.path) || 'sin extensión';
      const item = byExt.get(label) ?? { label, bytes: 0, items: 0 };
      item.bytes += f.size;
      item.items++;
      byExt.set(label, item);
    }
    const local = loc.plan.source.kind === 'files' && loc.plan.source.access === 'local';
    return {
      files: count,
      directories: dirs.size,
      symlinks,
      bytes,
      byType: [...byExt.values()].sort((a, b) => b.bytes - a.bytes).slice(0, 8),
      byStatus: [...byStatus].map(([status, n]) => ({ status, count: n })).sort((a, b) => b.count - a.count),
      largest: files.filter((f) => f.kind === 'file').sort((a, b) => b.size - a.size).slice(0, 8),
      hasCtime: local,
      hasBtime: local,
    };
  }
}

function sourceOf(loc: Located): { kind: 'database' | 'files'; title: string } {
  const s = loc.plan.source;
  return s.kind === 'database' ? { kind: 'database', title: s.database } : { kind: 'files', title: s.root };
}

function opt<K extends string, V>(key: K, value: V | undefined): Partial<Record<K, V>> {
  return value === undefined ? {} : ({ [key]: value } as Record<K, V>); // computed key: TS widens it to `string`
}

// ---------------------------------------------------------------------------
// HTML export (the real backend renders the same sections)
// ---------------------------------------------------------------------------

function esc(text: string): string {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
}

function reportHtml(r: VersionReportDto): string {
  const s = r.summary;
  const row = (k: string, v: string) => `<tr><th>${esc(k)}</th><td>${esc(v)}</td></tr>`;
  const sections: string[] = [];
  sections.push(
    `<table class="kv">${[
      row('Tarea', s.planName),
      row('Servidor', s.serverName),
      row('Creada', s.createdAt),
      row('Fichero', s.file),
      row('Contenido', s.contents),
      row('Original', formatBytes(s.originalBytes, 'es')),
      row('Comprimido', formatBytes(s.storedBytes, 'es')),
      row('SHA-256', s.sha256),
      row('Avisos', String(s.warnings)),
    ].join('')}</table>`,
  );
  if (!r.hasIndex) sections.push('<p class="note">Esta versión es anterior al índice: solo hay resumen.</p>');
  if (r.phases.length > 0) {
    sections.push(`<h2>Fases</h2><table><tr><th>Fase</th><th>Duración</th><th>Resultado</th></tr>${r.phases.map((p) => `<tr><td>${esc(p.phase)}</td><td>${(p.durationMs / 1000).toFixed(1)} s</td><td>${esc(p.outcome ?? '')}</td></tr>`).join('')}</table>`);
  }
  if (r.tables.length > 0) {
    sections.push(
      `<h2>Tablas</h2><table><tr><th>Tabla</th><th>Filas</th><th>Datos</th><th>Índices</th><th>Volcado</th><th>Huella</th></tr>${r.tables
        .map((t) => `<tr><td>${esc(t.name)}</td><td>${formatNumber(t.rows ?? 0, 'es')}</td><td>${formatBytes(t.dataBytes ?? 0, 'es')}</td><td>${formatBytes(t.indexBytes ?? 0, 'es')}</td><td>${formatBytes(t.dumpBytes ?? 0, 'es')}</td><td><code>${esc((t.dumpSha256 ?? '').slice(0, 12))}</code></td></tr>`)
        .join('')}</table>`,
    );
  }
  if (r.tree) {
    sections.push(`<h2>Ficheros</h2><p>${formatNumber(r.tree.files, 'es')} ficheros · ${formatNumber(r.tree.directories, 'es')} carpetas · ${formatBytes(r.tree.bytes, 'es')}</p><table><tr><th>Tipo</th><th>Ficheros</th><th>Tamaño</th></tr>${r.tree.byType.map((b) => `<tr><td>${esc(b.label)}</td><td>${b.items ?? 0}</td><td>${formatBytes(b.bytes, 'es')}</td></tr>`).join('')}</table>`);
  }
  if (r.warnings.length > 0) sections.push(`<h2>Avisos</h2><ul>${r.warnings.map((w) => `<li><code>${esc(w.code)}</code> ${esc(w.message)}</li>`).join('')}</ul>`);
  if (r.log.length > 0) sections.push(`<h2>Log</h2><pre>${r.log.map((l) => esc(`${l.at}  ${l.level.toUpperCase().padEnd(5)}  ${l.message}`)).join('\n')}</pre>`);
  return `<!DOCTYPE html>
<html lang="es"><head><meta charset="utf-8"><title>Informe · ${esc(s.planName)} · ${esc(s.createdAt)}</title>
<style>body{font:14px/1.5 -apple-system,system-ui,sans-serif;margin:40px auto;max-width:960px;color:#1d2430;padding:0 24px}h1{font-size:22px;margin:0 0 4px}h2{font-size:16px;margin:28px 0 8px}table{border-collapse:collapse;width:100%}th,td{text-align:left;padding:4px 8px;border-bottom:1px solid #e3e7ee;vertical-align:top}.kv th{width:160px;color:#5b6576;font-weight:500}code,pre{font:12px ui-monospace,Menlo,monospace}pre{background:#f5f7fa;padding:12px;border-radius:8px;overflow:auto}.note{color:#8a5a00}</style>
</head><body><h1>Informe de la versión</h1><p>${esc(s.planName)} · ${esc(s.serverName)} · Arka ${esc(s.appVersion ?? '')}</p>
${sections.join('\n')}
</body></html>`;
}
