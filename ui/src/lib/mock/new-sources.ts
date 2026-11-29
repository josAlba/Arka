/**
 * `?newSources=1`: a server `data-01` with MongoDB, Redis (through SSH), SFTP and
 * Docker, and one task of each new kind (a MongoDB database, the Redis RDB and a Docker
 * volume), with their history. Also what `BrowseSource` and `ListDockerVolumes` see there.
 */
import type { DatabaseEntryDto, DockerVolumeDto, TableEntryDto } from '../contracts';
import { ActivityLog, buildPlanHistory } from './history';
import { createRandom } from './random';
import { failureMessage, hostKeyOf, nextRunAt, planFromSeed, type PlanSeed } from './scenario';
import { DAY, type MockServer, type MockWorld } from './world';

const MB = 1e6;
const GB = 1e9;
export const DATA_SERVER = 'srv-data-01';

const COLLECTIONS: TableEntryDto[] = [
  { name: 'orders', sizeBytes: 820 * MB, rows: 2_410_000 },
  { name: 'customers', sizeBytes: 210 * MB, rows: 312_000 },
  { name: 'events', sizeBytes: 160 * MB, rows: 5_200_000 },
  { name: 'products', sizeBytes: 44 * MB, rows: 18_200 },
  { name: 'carts', sizeBytes: 12 * MB, rows: 9_800 },
];
const ANALYTICS: TableEntryDto[] = [
  { name: 'pageviews', sizeBytes: 1.9 * GB, rows: 41_000_000 },
  { name: 'sessions', sizeBytes: 380 * MB, rows: 6_100_000 },
];
const KEYSPACES: TableEntryDto[] = [
  { name: 'db0', sizeBytes: 0, rows: 48_210 },
  { name: 'db1', sizeBytes: 0, rows: 1_904 },
];

/** Databases of a MongoDB access (`*` = the whole instance) or the Redis source. */
export function mockNewSourceDatabases(access: 'mongo' | 'redis'): DatabaseEntryDto[] {
  if (access === 'redis') return [{ name: 'redis', sizeBytes: 512 * MB, tableCount: KEYSPACES.length }];
  const size = (t: TableEntryDto[]) => t.reduce((s, x) => s + x.sizeBytes, 0);
  return [
    { name: '*', sizeBytes: size(COLLECTIONS) + size(ANALYTICS) },
    { name: 'analytics', sizeBytes: size(ANALYTICS), tableCount: ANALYTICS.length },
    { name: 'shop', sizeBytes: size(COLLECTIONS), tableCount: COLLECTIONS.length },
  ];
}

export function mockNewSourceTables(access: 'mongo' | 'redis', database: string): TableEntryDto[] | undefined {
  if (access === 'redis') return database === 'redis' ? structuredClone(KEYSPACES) : undefined;
  if (database === '*') return [];
  if (database === 'shop') return structuredClone(COLLECTIONS);
  if (database === 'analytics') return structuredClone(ANALYTICS);
  return undefined;
}

/** The volumes of a server with a Docker access. */
export function mockDockerVolumes(serverId: string): DockerVolumeDto[] {
  const volume = (name: string, users: { name: string; running: boolean }[]): DockerVolumeDto => ({
    name,
    driver: 'local',
    mountpoint: `/var/lib/docker/volumes/${name}/_data`,
    users,
  });
  if (serverId === DATA_SERVER) {
    return [
      volume('mongo_data', [{ name: 'mongo', running: true }]),
      volume('shop_uploads', [{ name: 'shop-web', running: true }, { name: 'shop-worker', running: true }]),
      volume('old_cache', []),
    ];
  }
  return [volume('shop_data', [{ name: 'shop-db', running: true }]), volume('shop_uploads', [{ name: 'shop-web', running: true }])];
}

export function addNewSources(world: MockWorld, now: number): void {
  const random = createRandom(31);
  const log = new ActivityLog(world);
  const from = now - 60 * DAY;
  const created = from - 2 * DAY;
  const host = '10.0.3.8';
  const server: MockServer = {
    id: DATA_SERVER,
    name: 'data-01',
    host,
    health: 'online',
    latencyMs: 6,
    accesses: [],
    appearance: { color: { kind: 'palette', color: 'identity-3' }, icon: { kind: 'library', key: 'database' } },
    accessConfigs: [
      { kind: 'mongo', port: 27017, user: 'backup', tls: 'disabled', hasSecret: true, authSource: 'admin' },
      { kind: 'redis', port: 6379, hasSecret: true, copy: 'ssh' },
      { kind: 'sftp', port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id_ed25519', hasSecret: false, hostKey: hostKeyOf(host) },
      { kind: 'docker', via: 'sftp', socket: '/var/run/docker.sock', monitoring: 'onDemand', hasSecret: false },
    ],
    versions: { mongo: 'MongoDB 7.0.14 (replica set rs0)', redis: 'Redis 7.4.1', sftp: 'OpenSSH_9.6p1', docker: 'Docker 27.3.1' },
  };
  server.accesses = server.accessConfigs.map((a) => a.kind);
  server.lastCheckedAt = new Date(now - 40_000).toISOString();
  world.knownHosts[`${host}:22`] = hostKeyOf(host);
  world.servers.push(server);

  const seeds: PlanSeed[] = [
    {
      id: 'plan-mongo-shop', name: 'shop (MongoDB)', serverId: DATA_SERVER,
      source: { kind: 'database', access: 'mongo', database: 'shop', selection: { all: true, tables: [], structureOnly: [] } },
      schedule: { kind: 'cron', expression: '30 2 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      createdAt: created, engineVersion: '7.0',
      sizeBytes: 1.25 * GB, itemCount: COLLECTIONS.length,
      breakdown: COLLECTIONS.map((c) => ({ label: c.name, bytes: c.sizeBytes, items: c.rows ?? 0 })),
      contentsLabel: '5 colecciones · 8 M documentos', throughputBps: 60 * MB, ratio: 0.31,
      failRate: 0, itemSamples: COLLECTIONS.map((c) => c.name),
    },
    {
      id: 'plan-redis', name: 'redis (Redis)', serverId: DATA_SERVER,
      source: { kind: 'database', access: 'redis', database: 'redis', selection: { all: true, tables: [], structureOnly: [] } },
      schedule: { kind: 'interval', everyMinutes: 360 },
      retention: { keepLast: 12, minKeep: 2 },
      createdAt: created, engineVersion: '7.4',
      sizeBytes: 180 * MB, itemCount: KEYSPACES.length,
      breakdown: KEYSPACES.map((k) => ({ label: k.name, bytes: 90 * MB, items: k.rows ?? 0 })),
      contentsLabel: '2 bases lógicas · 50.114 claves', throughputBps: 45 * MB, ratio: 0.62,
      failRate: 0, itemSamples: ['dump.rdb'],
    },
    {
      id: 'plan-volume', name: 'shop_uploads (Docker)', serverId: DATA_SERVER,
      source: {
        kind: 'files', access: 'docker', root: '/var/lib/docker/volumes/shop_uploads/_data',
        include: [], exclude: ['cache/'], followSymlinks: false, preserveMetadata: true,
        dockerVolume: { name: 'shop_uploads', pauseContainers: true },
      },
      schedule: { kind: 'cron', expression: '0 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      createdAt: created,
      sizeBytes: 2.4 * GB, itemCount: 9_420,
      breakdown: [{ label: 'Imágenes', bytes: 2.1 * GB, items: 8_900 }, { label: 'Otros', bytes: 0.3 * GB, items: 520 }],
      contentsLabel: '9.420 ficheros', throughputBps: 38 * MB, ratio: 0.93,
      failRate: 0, itemSamples: ['img/p-1823.jpg', 'img/p-2201.webp', 'docs/terms.pdf'],
    },
  ];
  for (const seed of seeds) {
    const plan = planFromSeed(seed, now);
    buildPlanHistory({ random, world, plan, serverName: server.name, spec: { from, to: now }, log, failureMessage: (phase) => failureMessage(plan, phase) });
    const next = nextRunAt(plan, now);
    if (next) plan.resource.nextRunAt = next;
    world.plans.push(plan);
  }
}
