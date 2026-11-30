/**
 * The living scenario of the mock backend :
 *   web-01     a MySQL DB `shop` + files `/var/www` → opens in 2 branches
 *   api-02     a single DB with GFS retention → integrated in the server node
 *   crm-db     offline, last copies failed (error)
 *   legacy     disabled (paused 12 days ago)
 *   nas-media  files with a warning (retention quota exceeded)
 * each with ~90 days of history, plus `?stress=1` (30 servers, 60 resources,
 * 5 active copies) and `?empty=1`.
 *
 * Strings here are DATA produced by the backend (error messages, formatted
 * contents), not UI copy — the real backend sends them too.
 */
import type {
  AccessConfigDto,
  AccessKind,
  BackupOptionsDto,
  BreakdownItemDto,
  RetentionPolicyDto,
  RunPhase,
  ScheduleDto,
  SettingsDto,
  SourceDto,
} from '../contracts';
import { nextFires, typicalIntervalMs } from '../schedule';
import { DEFAULT_SPACE_POLICY } from '../contracts-alerts';
import { ActivityLog, buildPlanHistory } from './history';
import { PALETTE_COLORS } from '@/design-system/identity';
import { exampleLogoPng, dataUrl } from './png';
import { between, createRandom, pick, type Random } from './random';
import { DAY, HOUR, MINUTE, markPreIndexVersions, type MockPlan, type MockServer, type MockWorld, type ResourceCore } from './world';

export { makeVersion, slugOf } from './history';

const GB = 1e9;
const MB = 1e6;
const TB = 1e12;

const iso = (ms: number) => new Date(ms).toISOString();
const REPO = '~/ArkaBackups';
/** The example uploaded image of the mock (nas-media). */
export const EXAMPLE_IMAGE_ID = '0193f1f2-1a2b-7c3d-8e4f-5a6b7c8d9e0f';

export const DEFAULT_OPTIONS: BackupOptionsDto = { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 };

export function defaultSettings(): SettingsDto {
  return {
    repositoryPath: REPO,
    stagingPath: '~/Library/Application Support/Arka/staging',
    maxConcurrentRuns: 3,
    perServerConcurrency: 1,
    serverConcurrency: {},
    launchAtLogin: true,
    openWindowAtLogin: false,
    dockIcon: 'whileWindowOpen',
    notifications: {
      runFailed: true,
      restoreFailed: true,
      lowSpace: true,
      hostKeyChanged: true,
      verificationFailed: true,
      runSucceeded: false,
      webhook: null,
    },
    verification: {
      enabled: true,
      everyDays: 7,
      windowStartHour: 1,
      windowEndHour: 6,
      lastPassAt: null,
      nextPassAt: null,
      running: false,
      checked: 0,
      total: 0,
    },
    runLogRetentionDays: 90,
    space: { ...DEFAULT_SPACE_POLICY },
  };
}

function localNode(): MockWorld['local'] {
  return {
    hostName: 'Mac mini del estudio',
    model: 'mac-mini',
    repositoryPath: REPO,
    mounted: true,
    totalBytes: 2 * TB,
    otherBytes: 0.62 * TB,
  };
}

function emptyWorld(now: number): MockWorld {
  return {
    local: localNode(),
    groups: [],
    servers: [],
    plans: [],
    deletedPlans: [],
    runs: [],
    activity: [],
    settings: defaultSettings(),
    knownHosts: {},
    images: {},
    bootedAt: now,
  };
}

/** Next fire after `now` (interval schedules keep their anchor). */
export function nextRunAt(plan: Pick<MockPlan, 'schedule' | 'anchor'>, now: number): string | undefined {
  const next = nextFires(plan.schedule, now, 1, plan.anchor)[0];
  return next !== undefined ? iso(next) : undefined;
}

export interface PlanSeed {
  id: string;
  name: string;
  serverId: string;
  source: SourceDto;
  schedule: ScheduleDto;
  anchor?: number;
  retention: RetentionPolicyDto;
  options?: Partial<BackupOptionsDto>;
  enabled?: boolean;
  createdAt: number;
  engineVersion?: string;
  sizeBytes: number;
  itemCount: number;
  breakdown: BreakdownItemDto[];
  contentsLabel: string;
  throughputBps: number;
  ratio: number;
  failRate?: number;
  itemSamples: string[];
}

/** The engine a database source shows (MongoDB and Redis: RF-56, RF-57; the rest as before). */
function engineOfAccess(access: AccessKind): 'mysql' | 'mongodb' | 'redis' {
  return access === 'mongo' ? 'mongodb' : access === 'redis' ? 'redis' : 'mysql';
}

export function planFromSeed(seed: PlanSeed, now: number): MockPlan {
  const access: AccessKind = seed.source.access;
  const resource: ResourceCore = {
    id: seed.id,
    serverId: seed.serverId,
    kind: seed.source.kind,
    access,
    // A SQLite file is titled by its path, like a files source (ADR-007).
    title:
      seed.source.kind === 'database' ? (seed.source.file?.path ?? seed.source.database) : (seed.source.dockerVolume?.name ?? seed.source.root),
    ...(seed.source.kind === 'database'
      ? seed.source.file
        ? { engine: 'sqlite' as const, engineVersion: seed.engineVersion ?? 'SQLite 3.46' }
        : { engine: engineOfAccess(access), engineVersion: seed.engineVersion ?? '8.4' }
      : {}),
    ...(seed.source.kind === 'files' && seed.source.dockerVolume ? { dockerVolume: true } : {}),
    sizeBytes: seed.sizeBytes,
    itemCount: seed.itemCount,
    enabled: seed.enabled ?? true,
  };
  const anchor = seed.anchor ?? seed.createdAt;
  return {
    resource,
    name: seed.name,
    source: seed.source,
    schedule: seed.schedule,
    anchor,
    retention: seed.retention,
    options: { ...DEFAULT_OPTIONS, ...seed.options },
    createdAt: iso(seed.createdAt),
    quotaExceeded: false,
    versions: [],
    breakdown: seed.breakdown,
    contentsLabel: seed.contentsLabel,
    throughputBps: seed.throughputBps,
    ratio: seed.ratio,
    intervalMs: typicalIntervalMs(seed.schedule, now) ?? 7 * DAY,
    failRate: seed.failRate ?? 0.012,
    itemSamples: seed.itemSamples,
  };
}

function dbFailure(plan: MockPlan, phase: RunPhase): string {
  return phase === 'extracting'
    ? `Se perdió la conexión con MySQL mientras se volcaba \`${plan.itemSamples[0] ?? 'la base de datos'}\`. Se reintentará en la próxima ejecución.`
    : 'La verificación del zip no coincide con el volcado. La versión se ha descartado.';
}

export function failureMessage(plan: MockPlan, phase: RunPhase): string {
  if (plan.resource.kind === 'database') return dbFailure(plan, phase);
  return 'El servidor SFTP cerró la sesión durante la transferencia. Se reintentará en la próxima ejecución.';
}

const SHOP_TABLES: BreakdownItemDto[] = [
  { label: 'orders', bytes: 412 * MB, items: 1_240_000 },
  { label: 'order_items', bytes: 298 * MB, items: 3_610_000 },
  { label: 'customers', bytes: 176 * MB, items: 284_000 },
  { label: 'audit_log', bytes: 141 * MB, items: 2_100_000 },
  { label: 'products', bytes: 118 * MB, items: 18_400 },
  { label: 'sessions', bytes: 92 * MB, items: 410_000 },
  { label: 'payments', bytes: 71 * MB, items: 1_190_000 },
  { label: '35 más', bytes: 72 * MB },
];

const WWW_TYPES: BreakdownItemDto[] = [
  { label: 'Imágenes', bytes: 1.9 * GB, items: 9_820 },
  { label: 'PHP', bytes: 0.52 * GB, items: 5_140 },
  { label: 'JavaScript', bytes: 0.38 * GB, items: 1_960 },
  { label: 'Hojas de estilo', bytes: 0.14 * GB, items: 610 },
  { label: 'Otros', bytes: 0.26 * GB, items: 710 },
];

const ALL_TABLES = { all: true, tables: [], structureOnly: [] };

function mysql(port: number, user: string, tls: 'disabled' | 'preferred' | 'required'): AccessConfigDto {
  return { kind: 'mysql', port, user, tls, hasSecret: true };
}

/** Deterministic host key of a simulated SSH server ("SHA256:…", 43 base64 chars). */
export function hostKeyOf(host: string): string {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
  let h = 2166136261;
  for (let i = 0; i < host.length; i++) h = Math.imul(h ^ host.charCodeAt(i), 16777619);
  const random = createRandom(h >>> 0);
  let out = 'SHA256:';
  for (let i = 0; i < 43; i++) out += alphabet[Math.floor(random() * 64)];
  return out;
}

function sftp(host: string, port: number, user: string, auth: 'password' | 'key'): AccessConfigDto {
  return {
    kind: 'sftp',
    port,
    user,
    auth,
    hasSecret: auth === 'password',
    ...(auth === 'key' ? { privateKeyPath: '~/.ssh/id_ed25519' } : {}),
    hostKey: hostKeyOf(host),
  };
}

/**
 * The base story. `showcase` adds the group "Tienda online" with four more servers in other
 * colours and states (offline, pending, a second copy in progress), for the identity captures.
 */
export function buildBaseWorld(now: number, seed = 7, historyDays = 90, showcase = false): MockWorld {
  const random = createRandom(seed);
  const world = emptyWorld(now);
  const log = new ActivityLog(world);
  const from = now - historyDays * DAY;
  const crmOfflineSince = now - 52 * MINUTE;

  // Server groups (SDD §6.10): Producción, Clientes and servers without a group.
  world.groups = [
    {
      id: 'grp-produccion', name: 'Producción', position: 0,
      appearance: { color: { kind: 'palette', color: 'identity-8' }, icon: { kind: 'library', key: 'rocket' } },
    },
    {
      id: 'grp-clientes', name: 'Clientes', position: 1,
      appearance: { color: { kind: 'palette', color: 'identity-11' }, icon: { kind: 'library', key: 'briefcase' } },
    },
  ];
  // An uploaded image (the logo of nas-media), as the backend would store it.
  world.images[EXAMPLE_IMAGE_ID] = { url: dataUrl(exampleLogoPng(), 'png'), key: 'example-logo', createdAt: from };
  const servers: MockServer[] = [
    {
      groupId: 'grp-produccion',
      id: 'srv-web-01', name: 'web-01', host: '10.0.0.12', health: 'online', latencyMs: 4, accesses: [],
      appearance: { icon: { kind: 'library', key: 'store' } },
      accessConfigs: [mysql(3306, 'backup', 'preferred'), sftp('10.0.0.12', 22, 'deploy', 'key')],
      versions: { mysql: 'MySQL 8.4.3', sftp: 'OpenSSH_9.6p1 Ubuntu-3ubuntu13' },
    },
    {
      groupId: 'grp-produccion',
      id: 'srv-api-02', name: 'api-02', host: 'api-02.internal', health: 'online', latencyMs: 11, accesses: [],
      appearance: { color: { kind: 'palette', color: 'identity-5' }, icon: { kind: 'library', key: 'code' } },
      accessConfigs: [mysql(3306, 'arka', 'required')],
      versions: { mysql: 'MariaDB 11.4.2' },
    },
    {
      groupId: 'grp-clientes',
      id: 'srv-crm-db', name: 'crm-db', host: '192.168.4.20', health: 'offline', offlineSince: iso(crmOfflineSince), accesses: [],
      appearance: { icon: { kind: 'library', key: 'users' } },
      accessConfigs: [mysql(3306, 'backup', 'disabled')],
      versions: { mysql: 'MySQL 8.0.39' },
    },
    {
      id: 'srv-legacy', name: 'legacy', host: 'legacy.lan', health: 'unknown', accesses: [],
      accessConfigs: [sftp('legacy.lan', 2222, 'root', 'password')],
      versions: { sftp: 'OpenSSH_7.4' },
    },
    {
      groupId: 'grp-clientes',
      id: 'srv-nas-media', name: 'nas-media', host: 'nas.local', health: 'online', latencyMs: 2, accesses: [],
      appearance: { color: { kind: 'palette', color: 'identity-2' }, icon: { kind: 'image', id: EXAMPLE_IMAGE_ID } },
      accessConfigs: [sftp('nas.local', 22, 'arka', 'key')],
      versions: { sftp: 'OpenSSH_8.2 (Synology DSM 7.2)' },
    },
  ];
  for (const s of servers) {
    s.accesses = s.accessConfigs.map((a) => a.kind);
    // legacy is not probed while all its tasks are paused.
    s.lastCheckedAt = iso(s.id === 'srv-legacy' ? now - 12 * DAY : now - 40_000);
    for (const a of s.accessConfigs) if (a.kind === 'sftp' && a.hostKey) world.knownHosts[`${s.host}:${a.port}`] = a.hostKey;
  }
  world.servers = servers;

  const created = from - 2 * DAY;
  const seeds: PlanSeed[] = [
    {
      id: 'plan-shop', name: 'shop (MySQL)', serverId: 'srv-web-01',
      source: { kind: 'database', access: 'mysql', database: 'shop', selection: { all: true, tables: [], structureOnly: ['sessions'] } },
      schedule: { kind: 'cron', expression: '15 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      createdAt: created, engineVersion: '8.4',
      sizeBytes: 1.38 * GB, itemCount: 42, breakdown: SHOP_TABLES, contentsLabel: '42 tablas · 1,8 M filas',
      throughputBps: 48 * MB, ratio: 0.154, itemSamples: SHOP_TABLES.slice(0, 7).map((t) => t.label),
    },
    {
      id: 'plan-www', name: '/var/www (SFTP)', serverId: 'srv-web-01',
      source: { kind: 'files', access: 'sftp', root: '/var/www', include: [], exclude: ['node_modules/', '*.log', 'shop/storage/cache/'], followSymlinks: false, preserveMetadata: true },
      schedule: { kind: 'cron', expression: '0 4 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      createdAt: created,
      sizeBytes: 3.2 * GB, itemCount: 18_240, breakdown: WWW_TYPES, contentsLabel: '18.240 ficheros',
      throughputBps: 36 * MB, ratio: 0.71, options: { compressionLevel: 3 },
      itemSamples: [
        '/var/www/shop/public/img/p-1823.jpg',
        '/var/www/shop/app/Http/Kernel.php',
        '/var/www/shop/public/build/app.4f2c.js',
        '/var/www/blog/wp-content/uploads/2026/11/hero.webp',
        '/var/www/shop/resources/css/app.css',
      ],
    },
    {
      id: 'plan-api', name: 'api_prod (MariaDB)', serverId: 'srv-api-02',
      source: { kind: 'database', access: 'mysql', database: 'api_prod', selection: ALL_TABLES },
      schedule: { kind: 'interval', everyMinutes: 360 },
      anchor: now + 4 * MINUTE,
      retention: { gfs: { daily: 7, weekly: 4, monthly: 6, yearly: 1 }, minKeep: 3 },
      options: { method: 'zstd', compressionLevel: 7 },
      createdAt: created, engineVersion: 'MariaDB 11.4',
      sizeBytes: 640 * MB, itemCount: 28,
      breakdown: [
        { label: 'events', bytes: 260 * MB, items: 4_900_000 },
        { label: 'tokens', bytes: 120 * MB, items: 880_000 },
        { label: 'users', bytes: 96 * MB, items: 210_000 },
        { label: 'webhooks', bytes: 70 * MB, items: 640_000 },
        { label: '24 más', bytes: 94 * MB },
      ],
      contentsLabel: '28 tablas · 6,6 M filas', throughputBps: 31 * MB, ratio: 0.18,
      itemSamples: ['events', 'tokens', 'users', 'webhooks'],
    },
    {
      id: 'plan-crm', name: 'crm (MySQL)', serverId: 'srv-crm-db',
      source: { kind: 'database', access: 'mysql', database: 'crm', selection: ALL_TABLES },
      schedule: { kind: 'cron', expression: '0 * * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      createdAt: created, engineVersion: '8.0',
      sizeBytes: 2.1 * GB, itemCount: 64,
      breakdown: [
        { label: 'contacts', bytes: 820 * MB },
        { label: 'deals', bytes: 510 * MB },
        { label: 'notes', bytes: 400 * MB },
        { label: '61 más', bytes: 370 * MB },
      ],
      contentsLabel: '64 tablas · 3,2 M filas', throughputBps: 40 * MB, ratio: 0.16, failRate: 0.0025,
      itemSamples: ['contacts', 'deals', 'notes'],
    },
    {
      id: 'plan-legacy', name: '/srv/legacy-app (SFTP)', serverId: 'srv-legacy',
      source: { kind: 'files', access: 'sftp', root: '/srv/legacy-app', include: [], exclude: ['cache/', 'logs/'], followSymlinks: false, preserveMetadata: true },
      schedule: { kind: 'cron', expression: '0 1 * * 1' },
      retention: { keepLast: 4, minKeep: 1 },
      enabled: false, createdAt: created,
      sizeBytes: 870 * MB, itemCount: 6_412,
      breakdown: [
        { label: 'PHP', bytes: 420 * MB, items: 3_900 },
        { label: 'Plantillas', bytes: 260 * MB, items: 1_800 },
        { label: 'Otros', bytes: 190 * MB, items: 712 },
      ],
      contentsLabel: '6.412 ficheros', throughputBps: 22 * MB, ratio: 0.62,
      itemSamples: ['/srv/legacy-app/index.php'],
    },
    {
      id: 'plan-media', name: '/volume1/media (SFTP)', serverId: 'srv-nas-media',
      source: { kind: 'files', access: 'sftp', root: '/volume1/media', include: [], exclude: ['@eaDir/', '*.tmp'], followSymlinks: false, preserveMetadata: true },
      schedule: { kind: 'cron', expression: '0 2 * * 0' },
      retention: { keepLast: 5, maxTotalBytes: 120 * GB, minKeep: 3 },
      // Incremental (ADR-013): a large media library that changes little.
      options: { compressionLevel: 1, timeoutMinutes: 240, format: 'dedup', fullReadEveryDays: 30 },
      createdAt: created,
      sizeBytes: 48.6 * GB, itemCount: 9_412,
      breakdown: [
        { label: 'Vídeo', bytes: 31.2 * GB, items: 412 },
        { label: 'Fotos RAW', bytes: 12.8 * GB, items: 6_210 },
        { label: 'Audio', bytes: 3.1 * GB, items: 2_480 },
        { label: 'Otros', bytes: 1.5 * GB, items: 310 },
      ],
      contentsLabel: '9.412 ficheros', throughputBps: 92 * MB, ratio: 0.97, failRate: 0.04,
      itemSamples: [
        '/volume1/media/video/2026/boda-ana-luis.mov',
        '/volume1/media/raw/2026-11/DSC_4410.NEF',
        '/volume1/media/audio/podcast-ep42.wav',
      ],
    },
  ];

  // Configuration audit at the beginning of the story.
  for (const s of servers) {
    log.add({ at: created - 2 * HOUR, category: 'config', level: 'info', serverId: s.id, message: `Servidor añadido: ${s.name} (${s.host})` });
  }
  log.add({ at: created - 3 * HOUR, category: 'system', level: 'info', message: `Repositorio creado en ${REPO}` });

  const specs: Record<string, Parameters<typeof buildPlanHistory>[0]['spec']> = {
    'plan-shop': { from, to: now, pinAround: now - 41 * DAY },
    'plan-www': { from, to: now, pinAround: now - 6 * DAY },
    'plan-api': { from, to: now },
    'plan-crm': {
      from,
      to: now,
      outageFrom: now - 3 * HOUR - 5 * MINUTE,
      outageError: 'Sin respuesta de 192.168.4.20:3306 tras 10 s. Comprueba que el servidor está encendido y accesible.',
    },
    'plan-legacy': { from, to: now - 12 * DAY },
    // A corrupt version (RF-22) on the line that already has a warning (quota exceeded).
    'plan-media': { from, to: now, corruptIndex: 2 },
  };

  for (const s of seeds) {
    const plan = planFromSeed(s, now);
    const server = servers.find((x) => x.id === s.serverId);
    log.add({ at: created + MINUTE, category: 'config', level: 'info', serverId: s.serverId, planId: s.id, message: `Tarea creada: ${s.name}` });
    const spec = specs[s.id] ?? { from, to: now };
    buildPlanHistory({ random, world, plan, serverName: server?.name ?? '', spec, log, failureMessage: (phase) => failureMessage(plan, phase) });
    if (plan.resource.enabled) {
      const next = nextRunAt(plan, now);
      if (next) plan.resource.nextRunAt = next;
    }
    world.plans.push(plan);
  }

  // Audit and health stories.
  log.add({ at: now - 30 * DAY, category: 'config', level: 'info', serverId: 'srv-api-02', planId: 'plan-api', message: 'Retención de api_prod (MariaDB) cambiada: últimas 14 → GFS 7·4·6·1 (mínimo 3)' });
  log.add({ at: now - 12 * DAY, category: 'config', level: 'info', serverId: 'srv-legacy', planId: 'plan-legacy', message: 'Tarea desactivada: /srv/legacy-app (SFTP)' });
  log.add({ at: now - 12 * DAY + MINUTE, category: 'health', level: 'warn', serverId: 'srv-legacy', message: 'legacy ya no se comprueba: todas sus tareas están desactivadas' });
  log.add({ at: now - 20 * DAY, category: 'health', level: 'warn', serverId: 'srv-nas-media', message: 'nas-media responde lento (480 ms)' });
  log.add({ at: now - 20 * DAY + 2 * HOUR, category: 'health', level: 'info', serverId: 'srv-nas-media', message: 'nas-media vuelve a responder con normalidad (3 ms)' });
  log.add({ at: now - 34 * DAY, category: 'health', level: 'error', serverId: 'srv-web-01', message: 'web-01 sin conexión (timeout 10 s)' });
  log.add({ at: now - 34 * DAY + 47 * MINUTE, category: 'health', level: 'info', serverId: 'srv-web-01', message: 'web-01 vuelve a estar en línea (4 ms)' });
  log.add({ at: crmOfflineSince, category: 'health', level: 'error', serverId: 'srv-crm-db', message: 'crm-db sin conexión (timeout 10 s)' });
  log.add({ at: now - 3 * HOUR - 10 * MINUTE, category: 'health', level: 'warn', serverId: 'srv-crm-db', message: 'crm-db responde lento (2.300 ms)' });
  for (let d = historyDays - 3; d > 0; d -= 9) {
    log.add({ at: now - d * DAY + 8 * HOUR, category: 'system', level: 'info', message: 'Arka se ha iniciado' });
  }
  log.add({ at: now - 61 * DAY + 8 * HOUR + MINUTE, category: 'system', level: 'warn', message: 'Ejecución perdida mientras el Mac dormía: shop (MySQL) se recupera ahora (misfire RunOnce)' });
  log.add({ at: now - 15 * DAY, category: 'system', level: 'warn', message: 'Queda poco espacio en el disco del repositorio (8 % libre)' });
  log.add({ at: now - 15 * DAY + 3 * HOUR, category: 'system', level: 'info', message: 'Espacio liberado en el disco del repositorio (31 % libre)' });
  log.add({ at: now - 90_000, category: 'system', level: 'info', message: 'Arka se ha iniciado' });

  if (showcase) addShowcase(world, { random, log, now, from, created });

  log.finalize();
  world.runs.sort((a, b) => a.startedAt - b.startedAt);
  markPreIndexVersions(world, now);
  return world;
}

interface StoryContext {
  random: Random;
  log: ActivityLog;
  now: number;
  from: number;
  created: number;
}

/** "Tienda online": four servers with their own colours, icons and states. */
function addShowcase(world: MockWorld, { random, log, now, from, created }: StoryContext): void {
  world.groups.push({
    id: 'grp-tienda',
    name: 'Tienda online',
    position: world.groups.length,
    appearance: { color: { kind: 'palette', color: 'identity-4' }, icon: { kind: 'library', key: 'shopping-cart' } },
  });
  const extra: MockServer[] = [
    {
      groupId: 'grp-tienda', id: 'srv-analytics', name: 'analytics', host: '10.0.2.30', health: 'online', latencyMs: 7, accesses: [],
      appearance: { color: { kind: 'palette', color: 'identity-9' }, icon: { kind: 'library', key: 'chart' } },
      accessConfigs: [mysql(3306, 'backup', 'preferred')], versions: { mysql: 'MySQL 8.4.3' },
    },
    {
      groupId: 'grp-tienda', id: 'srv-pos', name: 'pos-tienda', host: '10.0.2.41', health: 'offline', offlineSince: iso(now - 18 * MINUTE), accesses: [],
      appearance: { color: { kind: 'custom', hue: 140 }, icon: { kind: 'library', key: 'credit-card' } },
      accessConfigs: [mysql(3306, 'backup', 'preferred')], versions: { mysql: 'MySQL 8.0.39' },
    },
    {
      groupId: 'grp-tienda', id: 'srv-mail', name: 'mail-01', host: 'mail.lan', health: 'online', latencyMs: 5, accesses: [],
      appearance: { color: { kind: 'palette', color: 'identity-12' }, icon: { kind: 'library', key: 'mail' } },
      accessConfigs: [sftp('mail.lan', 22, 'backup', 'key')], versions: { sftp: 'OpenSSH_9.6p1' },
    },
    {
      groupId: 'grp-tienda', id: 'srv-staging', name: 'staging', host: 'staging.lan', health: 'online', latencyMs: 9, accesses: [],
      appearance: { color: { kind: 'palette', color: 'identity-6' }, icon: { kind: 'library', key: 'flask' } },
      accessConfigs: [sftp('staging.lan', 22, 'deploy', 'key')], versions: { sftp: 'OpenSSH_9.6p1' },
    },
  ];
  for (const s of extra) {
    s.accesses = s.accessConfigs.map((a) => a.kind);
    s.lastCheckedAt = iso(now - 40_000);
    for (const a of s.accessConfigs) if (a.kind === 'sftp' && a.hostKey) world.knownHosts[`${s.host}:${a.port}`] = a.hostKey;
    world.servers.push(s);
  }
  const db = (id: string, serverId: string, database: string, size: number): PlanSeed => ({
    id, name: `${database} (MySQL)`, serverId,
    source: { kind: 'database', access: 'mysql', database, selection: ALL_TABLES },
    schedule: { kind: 'cron', expression: '30 2 * * *' },
    retention: { keepLast: 7, minKeep: 1 },
    createdAt: created, engineVersion: '8.4', sizeBytes: size, itemCount: 36,
    breakdown: [{ label: 'Todo', bytes: size }], contentsLabel: '36 tablas',
    throughputBps: 54 * MB, ratio: 0.2, failRate: 0, itemSamples: ['orders', 'events', 'sessions'],
  });
  const files = (id: string, serverId: string, root: string, size: number, schedule: ScheduleDto, anchor?: number): PlanSeed => ({
    id, name: `${root} (SFTP)`, serverId,
    source: { kind: 'files', access: 'sftp', root, include: [], exclude: [], followSymlinks: false, preserveMetadata: true },
    schedule, ...(anchor !== undefined ? { anchor } : {}),
    retention: { keepLast: 7, minKeep: 1 },
    createdAt: created, sizeBytes: size, itemCount: 12_400,
    breakdown: [{ label: 'Todo', bytes: size }], contentsLabel: '12.400 ficheros',
    throughputBps: 40 * MB, ratio: 0.6, failRate: 0, itemSamples: [`${root}/index.html`],
  });
  const seeds = [
    db('plan-analytics', 'srv-analytics', 'analytics', 4.2 * GB),
    db('plan-pos', 'srv-pos', 'pos', 380 * MB),
    files('plan-mail', 'srv-mail', '/var/mail', 6.4 * GB, { kind: 'interval', everyMinutes: 240 }, now + 3 * MINUTE),
    files('plan-staging', 'srv-staging', '/srv/staging', 1.1 * GB, { kind: 'cron', expression: '0 5 * * *' }),
  ];
  for (const s of seeds) {
    const plan = planFromSeed(s, now);
    const server = extra.find((x) => x.id === s.serverId);
    buildPlanHistory({ random, world, plan, serverName: server?.name ?? '', spec: { from, to: now }, log, failureMessage: (phase) => failureMessage(plan, phase) });
    const next = nextRunAt(plan, now);
    if (next) plan.resource.nextRunAt = next;
    world.plans.push(plan);
  }
}

export function buildEmptyWorld(now = Date.now()): MockWorld {
  const world = emptyWorld(now);
  world.local = { ...localNode(), otherBytes: 0.41 * TB };
  markPreIndexVersions(world, now);
  return world;
}

const STRESS_ICONS = ['server', 'database', 'store', 'cloud', 'globe', 'users', 'mail', 'chart', 'code', 'truck', 'rocket', 'building', 'shield'];
const STRESS_DB = ['shop', 'billing', 'analytics', 'auth', 'cms', 'erp', 'orders', 'search'];
const STRESS_FS = ['/var/www', '/srv/uploads', '/home/deploy', '/etc', '/opt/app/storage', '/var/lib/docker/volumes'];

function stressSchedule(random: Random): ScheduleDto {
  return pick(random, [
    { kind: 'cron', expression: '0 * * * *' },
    { kind: 'interval', everyMinutes: 360 },
    { kind: 'cron', expression: '0 3 * * *' },
    { kind: 'cron', expression: '30 2 * * *' },
    { kind: 'cron', expression: '0 2 * * 0' },
  ] satisfies ScheduleDto[]);
}

/** `?stress=1`: 30 servers, 60 resources (10×1, 10×2, 10×3) and 5 active copies. */
export function buildStressWorld(now: number, seed = 11): MockWorld {
  const random = createRandom(seed);
  const world = emptyWorld(now);
  world.local = { ...localNode(), totalBytes: 8 * TB };
  const log = new ActivityLog(world);
  const historyFrom = now - 7 * DAY;
  for (let s = 0; s < 30; s++) {
    const name = `srv-${String(s + 1).padStart(2, '0')}`;
    const serverId = `srv-stress-${s}`;
    const host = `10.1.${Math.floor(s / 10)}.${(s % 10) + 10}`;
    const offline = s === 7 || s === 19;
    const disabled = s === 12 || s === 25;
    const count = s % 3 === 0 ? 1 : s % 3 === 1 ? 2 : 3;
    const configs = new Map<AccessKind, AccessConfigDto>();
    for (let r = 0; r < count; r++) {
      const isDb = r === 0 ? random() < 0.6 : random() < 0.4;
      const access = isDb ? 'mysql' : random() < 0.8 ? 'sftp' : 'local';
      if (!configs.has(access)) configs.set(access, access === 'mysql' ? mysql(3306, 'backup', 'preferred') : access === 'sftp' ? sftp(host, 22, 'backup', 'key') : { kind: 'local' });
      const size = isDb ? between(random, 0.2, 6) * GB : between(random, 0.5, 40) * GB;
      const title = isDb ? pick(random, STRESS_DB) : pick(random, STRESS_FS);
      const source: SourceDto = isDb
        ? { kind: 'database', access: 'mysql', database: title, selection: ALL_TABLES }
        : { kind: 'files', access: access === 'local' ? 'local' : 'sftp', root: title, include: [], exclude: [], followSymlinks: false, preserveMetadata: true };
      const plan = planFromSeed(
        {
          id: `plan-stress-${s}-${r}`,
          name: `${title} (${isDb ? 'MySQL' : 'SFTP'})`,
          serverId,
          source,
          schedule: stressSchedule(random),
          anchor: now - random() * 6 * HOUR,
          retention: { keepLast: 7, minKeep: 1 },
          enabled: !disabled,
          createdAt: historyFrom - DAY,
          engineVersion: pick(random, ['8.0', '8.4', 'MariaDB 11.4']),
          sizeBytes: size,
          itemCount: isDb ? Math.round(between(random, 8, 120)) : Math.round(between(random, 800, 90_000)),
          breakdown: [{ label: 'Todo', bytes: size }],
          contentsLabel: isDb ? 'tablas' : 'ficheros',
          throughputBps: between(random, 25, 90) * MB,
          ratio: isDb ? 0.17 : 0.7,
          failRate: 0.05,
          itemSamples: isDb ? ['orders', 'users', 'events'] : [`${title}/index.html`, `${title}/data.bin`],
        },
        now,
      );
      buildPlanHistory({
        random,
        world,
        plan,
        serverName: name,
        spec: { from: historyFrom, to: now, ...(offline ? { outageFrom: now - 40 * MINUTE, outageError: 'Conexión rechazada por el servidor.' } : {}) },
        log,
        failureMessage: (phase) => failureMessage(plan, phase),
      });
      if (random() < 0.1 && !disabled) plan.quotaExceeded = true;
      if (plan.resource.enabled) {
        const next = nextRunAt(plan, now);
        if (next) plan.resource.nextRunAt = next;
      }
      world.plans.push(plan);
    }
    world.servers.push({
      id: serverId,
      name,
      host,
      health: offline ? 'offline' : disabled ? 'unknown' : random() < 0.1 ? 'degraded' : 'online',
      ...(offline ? { offlineSince: iso(now - 40 * MINUTE) } : { latencyMs: Math.round(between(random, 2, 60)) }),
      accesses: [...configs.keys()],
      accessConfigs: [...configs.values()],
      versions: { mysql: 'MySQL 8.4.3', sftp: 'OpenSSH_9.6p1' },
      // Thirty identities: the palette in turn, every fifth one a free hue.
      appearance: {
        color: s % 5 === 4 ? { kind: 'custom', hue: 112 + ((s * 47) % 236) } : { kind: 'palette', color: PALETTE_COLORS[s % PALETTE_COLORS.length] ?? 'identity-1' },
        icon: { kind: 'library', key: STRESS_ICONS[s % STRESS_ICONS.length] ?? 'server' },
      },
    });
    for (const a of configs.values()) if (a.kind === 'sftp' && a.hostKey) world.knownHosts[`${host}:${a.port}`] = a.hostKey;
  }
  log.finalize();
  world.runs.sort((a, b) => a.startedAt - b.startedAt);
  markPreIndexVersions(world, now);
  return world;
}
