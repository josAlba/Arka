/**
 * The Containers tab in the mock (ADR-010, SDD §14.8): the Docker accesses of the base
 * story, an inventory per server, the user groups with their stable rules, the global
 * pause and the telemetry (metrics every 2 s of the watched servers, connection states).
 * It mirrors the backend rules: the status table of §14.8 and the `GroupMembershipResolver`
 * (first group by position; an exact rule is the reason over a pattern).
 */
import { hueOf, nextIdentityColor } from '@/design-system/identity';
import type { IconRef, IdentityColor, IdentityDto } from '../contracts';
import type {
  ConnectionStatus,
  ContainerAction,
  ContainerActionResultDto,
  ContainerDatabaseDto,
  ContainerDbEngine,
  ContainerLogChunk,
  ContainerLogsEndDto,
  ContainerLogsHandle,
  ContainerLogsOptions,
  MetricsHistoryDto,
  MetricsHistoryRange,
  ContainerConnectionEvent,
  ContainerDetailDto,
  ContainerDto,
  ContainerGroupDto,
  ContainerHealth,
  ContainerMapDto,
  ContainerMetricsDto,
  ContainerMetricsEvent,
  ContainerRefDto,
  ContainerServerDto,
  ContainerState,
  ContainerStatus,
  ContainerTargetDto,
  DockerAccessConfigDto,
  MembershipPreviewDto,
  MetricsSeriesDto,
  MonitoringMode,
  MoveOutcomeDto,
  SelectorDto,
  UnreachableKind,
} from '../contracts-containers';
import { STATUS_PRIORITY } from '../contracts-containers';
import type { ActivityDto, ReadModelInvalidatedEvent } from '../contracts';
import { BackendError } from '../errors';
import { databasesOf, dbEngineOf, logLine, metricsHistory, stamp } from './container-actions';
import { Emitter } from './emitter';
import { EngineError } from './engine';
import { createRandom, type Random } from './random';
import type { MockServer, MockWorld } from './world';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
/** Samples every 2 s (SDD §10.5). */
export const SAMPLE_MS = 2_000;
const WINDOW_MS = 10 * MINUTE;

interface MockContainer {
  serverId: string;
  id: string;
  name: string;
  image: string;
  project?: string;
  service?: string;
  state: ContainerState;
  exitCode?: number;
  oomKilled?: boolean;
  health: ContainerHealth;
  restarts: number;
  restartLoop: boolean;
  startedAt?: number;
  ports: string[];
  changedAt: number;
  /** Shape of its simulated load. */
  cpu: number;
  memMiB: number;
  memLimitMiB?: number;
  netKBps: number;
  labels?: Record<string, string>;
  mounts?: { kind: string; source: string; destination: string; readOnly: boolean }[];
  command?: string;
}

interface MockGroup {
  id: string;
  name: string;
  color: IdentityColor;
  icon?: IconRef;
  position: number;
  selectors: SelectorDto[];
}

interface DockerSeed {
  access: DockerAccessConfigDto;
  reachability?: { reason: UnreachableKind; detail: string; since: number };
  observedAgo?: number;
}

function hexId(seed: string): string {
  let h1 = 0x811c9dc5;
  let out = '';
  for (let round = 0; out.length < 64; round++) {
    for (const ch of `${seed}:${round}`) h1 = Math.imul(h1 ^ ch.charCodeAt(0), 16777619) >>> 0;
    out += h1.toString(16).padStart(8, '0');
  }
  return out.slice(0, 64);
}

function globMatch(pattern: string, value: string): boolean {
  const escaped = pattern.replace(/[.+^${}()|\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.');
  return new RegExp(`^${escaped}$`).test(value);
}

/** SDD §14.8: what a container shows from its last observation. */
export function statusOf(c: Pick<MockContainer, 'state' | 'exitCode' | 'oomKilled' | 'health' | 'restartLoop'>): ContainerStatus {
  const failed = (c.state === 'exited' && ((c.exitCode ?? 0) !== 0 || c.oomKilled === true)) || c.state === 'dead';
  if (failed) return 'failed';
  if (c.restartLoop || c.state === 'restarting' || c.health === 'unhealthy') return 'degraded';
  if (c.state === 'created' || (c.state === 'running' && c.health === 'starting')) return 'starting';
  if (c.state === 'running') return 'running';
  if (c.state === 'paused') return 'paused';
  return 'stopped';
}

export function worstStatus(statuses: readonly ContainerStatus[]): ContainerStatus {
  for (const s of STATUS_PRIORITY) if (statuses.includes(s)) return s;
  return 'noData';
}

function isExact(s: SelectorDto): boolean {
  return s.kind !== 'pattern';
}

function matches(s: SelectorDto, c: MockContainer): boolean {
  switch (s.kind) {
    case 'container':
      return s.serverId === c.serverId && s.name === c.name;
    case 'composeService':
      return s.serverId === c.serverId && s.project === c.project && s.service === c.service;
    case 'composeProject':
      return s.serverId === c.serverId && s.project === c.project;
    case 'pattern':
      return (
        (!s.serverId || s.serverId === c.serverId) &&
        (!s.name || globMatch(s.name, c.name)) &&
        (!s.image || globMatch(s.image, c.image)) &&
        Boolean(s.name || s.image)
      );
  }
}

function resolve(groups: readonly MockGroup[], c: MockContainer): { group: string; reason: 'exact' | 'pattern' } | undefined {
  for (const g of [...groups].sort((a, b) => a.position - b.position)) {
    const hits = g.selectors.filter((s) => matches(s, c));
    if (hits.some(isExact)) return { group: g.id, reason: 'exact' };
    if (hits.length > 0) return { group: g.id, reason: 'pattern' };
  }
  return undefined;
}

function sameSelector(a: SelectorDto, b: SelectorDto): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** Adds the Docker accesses of the story to the servers of the base world. */
function seedAccesses(world: MockWorld, now: number): Map<string, DockerSeed> {
  const seeds = new Map<string, DockerSeed>();
  const add = (serverId: string, access: DockerAccessConfigDto, extra: Omit<DockerSeed, 'access'> = {}) => {
    const server = world.servers.find((s) => s.id === serverId);
    if (!server) return;
    if (!server.accessConfigs.some((a) => a.kind === 'docker')) server.accessConfigs.push(access);
    server.accesses = server.accessConfigs.map((a) => a.kind);
    seeds.set(serverId, { access, ...extra });
  };
  const viaSftp = (monitoring: MonitoringMode): DockerAccessConfigDto => ({
    kind: 'docker',
    via: 'sftp',
    socket: '/var/run/docker.sock',
    monitoring,
    hasSecret: false,
  });
  const own = (monitoring: MonitoringMode, user = 'docker'): DockerAccessConfigDto => ({
    kind: 'docker',
    via: 'ssh',
    port: 22,
    user,
    auth: 'key',
    privateKeyPath: '~/.ssh/id_ed25519',
    socket: '/var/run/docker.sock',
    monitoring,
    hasSecret: false,
  });
  add('srv-web-01', viaSftp('onDemand'));
  add('srv-api-02', own('always'));
  add('srv-crm-db', own('onDemand'), { observedAgo: 2 * HOUR });
  add('srv-legacy', viaSftp('onDemand'), {
    reachability: { reason: 'socketPermission', detail: 'permission denied while trying to connect to /var/run/docker.sock', since: now - 25 * MINUTE },
    observedAgo: 26 * MINUTE,
  });
  add('srv-nas-media', viaSftp('off'), { observedAgo: 3 * DAY });
  add('srv-staging', viaSftp('always'));
  return seeds;
}

function seedContainers(now: number): MockContainer[] {
  const out: MockContainer[] = [];
  const c = (serverId: string, name: string, image: string, extra: Partial<MockContainer> = {}) => {
    out.push({
      serverId,
      id: hexId(`${serverId}/${name}`),
      name,
      image,
      state: 'running',
      health: 'none',
      restarts: 0,
      restartLoop: false,
      startedAt: now - 4 * DAY,
      ports: [],
      changedAt: now - 4 * DAY,
      cpu: 3,
      memMiB: 180,
      netKBps: 12,
      ...extra,
    });
  };
  const compose = (project: string, service: string) => ({
    project,
    service,
    labels: { 'com.docker.compose.project': project, 'com.docker.compose.service': service, 'com.docker.compose.version': '2.29.7' },
  });
  // web-01: the shop (compose), the proxy and a finished job.
  c('srv-web-01', 'shop-db', 'mysql:8.4', {
    ...compose('shop', 'db'),
    health: 'healthy',
    cpu: 12,
    memMiB: 1_946,
    memLimitMiB: 4_096,
    netKBps: 420,
    ports: ['3306/tcp'],
    mounts: [{ kind: 'volume', source: 'shop_db-data', destination: '/var/lib/mysql', readOnly: false }],
    command: 'mysqld',
  });
  c('srv-web-01', 'shop-api', 'acme/shop-api:2.1', {
    ...compose('shop', 'api'),
    state: 'restarting',
    restarts: 4,
    restartLoop: true,
    startedAt: now - 40_000,
    changedAt: now - 6 * MINUTE,
    cpu: 41,
    memMiB: 310,
    memLimitMiB: 512,
    netKBps: 6,
    command: 'node dist/server.js',
  });
  c('srv-web-01', 'shop-web', 'nginx:1.27', { ...compose('shop', 'web'), health: 'healthy', cpu: 2, memMiB: 38, netKBps: 1_900, ports: ['8080→80/tcp'] });
  c('srv-web-01', 'traefik', 'traefik:3.2', {
    startedAt: now - 21 * DAY,
    changedAt: now - 21 * DAY,
    cpu: 4,
    memMiB: 92,
    netKBps: 3_100,
    ports: ['80→80/tcp', '443→443/tcp'],
  });
  c('srv-web-01', 'image-cleanup', 'alpine:3.20', { state: 'exited', exitCode: 0, startedAt: now - 3 * HOUR, changedAt: now - 3 * HOUR, cpu: 0, memMiB: 0, netKBps: 0 });
  // api-02: the API stack and the observability.
  c('srv-api-02', 'api-app', 'ghcr.io/acme/api:5.4', { ...compose('api', 'app'), health: 'healthy', cpu: 28, memMiB: 760, memLimitMiB: 2_048, netKBps: 860, ports: ['8000/tcp'] });
  c('srv-api-02', 'api-worker', 'ghcr.io/acme/api:5.4', { ...compose('api', 'worker'), cpu: 17, memMiB: 540, memLimitMiB: 2_048, netKBps: 40 });
  c('srv-api-02', 'api-redis', 'redis:7.4', { ...compose('api', 'redis'), health: 'healthy', cpu: 3, memMiB: 120, memLimitMiB: 512, netKBps: 220 });
  c('srv-api-02', 'grafana', 'grafana/grafana:11.3', { ...compose('observability', 'grafana'), cpu: 2, memMiB: 210, netKBps: 18, ports: ['3000→3000/tcp'] });
  c('srv-api-02', 'prometheus', 'prom/prometheus:v2.55', { ...compose('observability', 'prometheus'), health: 'starting', startedAt: now - 20_000, changedAt: now - 20_000, cpu: 9, memMiB: 640, netKBps: 75 });
  c('srv-api-02', 'node-exporter', 'prom/node-exporter:v1.8', { cpu: 1, memMiB: 24, netKBps: 6 });
  // crm-db is offline: its last inventory.
  c('srv-crm-db', 'crm-mysql', 'mariadb:11', { health: 'healthy', cpu: 6, memMiB: 1_200, netKBps: 30 });
  c('srv-crm-db', 'crm-backup-agent', 'acme/crm-agent:1.0', { state: 'exited', exitCode: 137, oomKilled: true, changedAt: now - 2 * HOUR - 4 * MINUTE });
  // legacy: Docker does not answer (permission on the socket).
  c('srv-legacy', 'legacy-app', 'php:7.4-apache', { cpu: 4, memMiB: 260 });
  c('srv-legacy', 'legacy-cron', 'php:7.4-cli', { state: 'exited', exitCode: 0 });
  // nas-media: monitoring off, last inventory 3 days ago.
  c('srv-nas-media', 'jellyfin', 'jellyfin/jellyfin:10.10', { cpu: 6, memMiB: 900, netKBps: 2_000 });
  c('srv-nas-media', 'syncthing', 'syncthing/syncthing:1.28', { cpu: 2, memMiB: 140, netKBps: 90 });
  c('srv-nas-media', 'filebrowser', 'filebrowser/filebrowser:v2', { state: 'paused', cpu: 0, memMiB: 30 });
  // staging (showcase): a deploy in progress.
  c('srv-staging', 'staging-web', 'acme/shop-web:2.2-rc1', { ...compose('staging', 'web'), state: 'created', cpu: 0, memMiB: 0 });
  c('srv-staging', 'staging-api', 'acme/shop-api:2.2-rc1', { ...compose('staging', 'api'), health: 'unhealthy', cpu: 18, memMiB: 280, memLimitMiB: 512 });
  return out;
}

export class MockContainers {
  readonly metrics = new Emitter<ContainerMetricsEvent>();
  readonly connection = new Emitter<ContainerConnectionEvent>();
  paused = false;
  private watched = new Set<string>();
  private containers: MockContainer[];
  private groups: MockGroup[] = [];
  private seeds: Map<string, DockerSeed>;
  private observedAt = new Map<string, number>();
  private series = new Map<string, { at: number; m: ContainerMetricsDto }[]>();
  private lastSample = 0;
  private status = new Map<string, string>();
  private random: Random;
  private history: { serverId: string; name: string; ts: number; level: 'info' | 'warn' | 'error'; message: string }[] = [];

  constructor(
    private readonly world: MockWorld,
    private readonly identityOf: (s: MockServer) => IdentityDto,
    private readonly invalidated: Emitter<ReadModelInvalidatedEvent>,
    now: number,
    seed = 7,
  ) {
    this.random = createRandom(seed + 991);
    this.seeds = seedAccesses(world, now);
    const known = new Set(this.seeds.keys());
    this.containers = seedContainers(now).filter((c) => known.has(c.serverId));
    for (const [id, s] of this.seeds) this.observedAt.set(id, now - (s.observedAgo ?? 40_000));
    this.seedHistory(now);
    const has = (id: string) => known.has(id);
    if (has('srv-web-01')) {
      this.groups.push({
        id: 'cgrp-tienda',
        name: 'Tienda online',
        color: { kind: 'palette', color: 'identity-9' },
        icon: { kind: 'library', key: 'store' },
        position: 0,
        selectors: [
          { kind: 'composeProject', serverId: 'srv-web-01', project: 'shop' },
          ...(has('srv-staging') ? [{ kind: 'composeProject' as const, serverId: 'srv-staging', project: 'staging' }] : []),
        ],
      });
    }
    this.groups.push(
      {
        id: 'cgrp-datos',
        name: 'Bases de datos',
        color: { kind: 'palette', color: 'identity-5' },
        icon: { kind: 'library', key: 'database' },
        position: this.groups.length,
        selectors: [
          { kind: 'pattern', image: '*mysql*' },
          { kind: 'pattern', image: '*mariadb*' },
          { kind: 'pattern', image: 'redis*' },
        ],
      },
      {
        id: 'cgrp-observabilidad',
        name: 'Observabilidad',
        color: { kind: 'palette', color: 'identity-2' },
        icon: { kind: 'library', key: 'chart' },
        position: this.groups.length + 1,
        selectors: [{ kind: 'composeProject', serverId: 'srv-api-02', project: 'observability' }, { kind: 'pattern', name: 'node-exporter' }],
      },
    );
  }

  private seedHistory(now: number): void {
    const push = (serverId: string, name: string, ago: number, level: 'info' | 'warn' | 'error', message: string) =>
      this.history.push({ serverId, name, ts: now - ago, level, message });
    push('srv-web-01', 'shop-api', 9 * MINUTE, 'warn', '`shop-api` (web-01) se está reiniciando');
    push('srv-web-01', 'shop-api', 6 * MINUTE, 'warn', '`shop-api` (web-01) lleva 4 reinicios en 10 min');
    push('srv-web-01', 'shop-db', 4 * DAY, 'info', '`shop-db` (web-01) se ha recreado · mysql:8.4');
    push('srv-crm-db', 'crm-backup-agent', 2 * HOUR + 4 * MINUTE, 'error', '`crm-backup-agent` (crm-db) se ha detenido: código 137, sin memoria (OOM)');
  }

  // --- Read model ------------------------------------------------------------------------

  private docker(server: MockServer): DockerAccessConfigDto | undefined {
    const a = server.accessConfigs.find((x) => x.kind === 'docker');
    return a?.kind === 'docker' ? a : undefined;
  }

  private dockerServers(): { server: MockServer; access: DockerAccessConfigDto }[] {
    return this.world.servers.flatMap((server) => {
      const access = this.docker(server);
      return access ? [{ server, access }] : [];
    });
  }

  private live(server: MockServer, access: DockerAccessConfigDto): boolean {
    return access.monitoring !== 'off' && !this.paused && server.health !== 'offline' && !this.seeds.get(server.id)?.reachability;
  }

  private containerDto(c: MockContainer, live: boolean): ContainerDto {
    const m = resolve(this.groups, c);
    return {
      serverId: c.serverId,
      id: c.id,
      name: c.name,
      image: c.image,
      ...(c.project ? { project: c.project } : {}),
      ...(c.service ? { service: c.service } : {}),
      state: c.state,
      ...(c.state === 'exited' ? { exitCode: c.exitCode ?? 0 } : {}),
      oomKilled: c.oomKilled === true,
      health: c.health,
      status: live ? statusOf(c) : 'noData',
      restarts: c.restarts,
      restartLoop: c.restartLoop,
      ...(c.startedAt ? { startedAt: new Date(c.startedAt).toISOString() } : {}),
      ports: c.ports,
      changedAt: new Date(c.changedAt).toISOString(),
      ...(m ? { groupId: m.group, membership: m.reason } : {}),
    };
  }

  map(now = Date.now()): ContainerMapDto {
    void now;
    const servers: ContainerServerDto[] = [];
    const liveOf = new Map<string, boolean>();
    for (const { server, access } of this.dockerServers()) {
      const live = this.live(server, access);
      liveOf.set(server.id, live);
      const mine = this.containers.filter((c) => c.serverId === server.id);
      const base = mine.map(statusOf);
      const seed = this.seeds.get(server.id);
      const observed = this.observedAt.get(server.id);
      servers.push({
        id: server.id,
        name: server.name,
        host: server.host,
        health: server.health,
        identity: this.identityOf(server),
        monitoring: access.monitoring,
        via: access.via,
        reachability: seed?.reachability ? 'unreachable' : observed ? 'reachable' : 'unknown',
        ...(seed?.reachability
          ? {
              unreachableReason: seed.reachability.reason,
              unreachableDetail: seed.reachability.detail,
              unreachableSince: new Date(seed.reachability.since).toISOString(),
            }
          : observed
            ? { engineVersion: server.id === 'srv-api-02' ? '26.1.4' : '27.3.1' }
            : {}),
        ...(observed ? { observedAt: new Date(observed).toISOString() } : {}),
        containerCount: mine.length,
        runningCount: mine.filter((c) => c.state === 'running').length,
        status: live ? worstStatus(base) : 'noData',
        problemCount: base.filter((s) => s === 'degraded' || s === 'failed').length,
        live,
      });
    }
    servers.sort((a, b) => a.name.localeCompare(b.name));
    const containers = this.containers
      .filter((c) => liveOf.has(c.serverId))
      .sort((a, b) => a.serverId.localeCompare(b.serverId) || a.name.localeCompare(b.name))
      .map((c) => this.containerDto(c, liveOf.get(c.serverId) === true));
    const groups: ContainerGroupDto[] = [...this.groups]
      .sort((a, b) => a.position - b.position)
      .map((g) => {
        const members = containers.filter((c) => c.groupId === g.id);
        return {
          id: g.id,
          name: g.name,
          color: g.color,
          hue: hueOf(g.color),
          ...(g.icon ? { icon: g.icon } : {}),
          position: g.position,
          selectors: g.selectors,
          unmatchedSelectors: g.selectors.flatMap((s, i) => (this.containers.some((c) => matches(s, c)) ? [] : [i])),
          containerCount: members.length,
          runningCount: members.filter((c) => c.state === 'running').length,
          status: members.length ? worstStatus(members.map((c) => c.status)) : 'noData',
        };
      });
    return { paused: this.paused, servers, groups, containers };
  }

  detail(serverId: string, containerId: string): ContainerDetailDto {
    const c = this.containers.find((x) => x.serverId === serverId && x.id === containerId);
    const entry = this.dockerServers().find((d) => d.server.id === serverId);
    if (!c || !entry) throw new EngineError('not_found');
    const live = this.live(entry.server, entry.access);
    const dbEngine = dbEngineOf(c.image);
    const history = this.history
      .filter((h) => h.serverId === serverId && h.name === c.name)
      .sort((a, b) => b.ts - a.ts)
      .map((h) => ({ ts: new Date(h.ts).toISOString(), level: h.level, message: h.message }));
    return {
      container: this.containerDto(c, live),
      ...(entry.access.monitoring !== 'off' && !this.paused
        ? live
          ? {
              live: {
                ports: c.ports,
                mounts: c.mounts ?? [],
                networks: [c.project ? `${c.project}_default` : 'bridge'],
                labels: Object.entries(c.labels ?? {}).map(([key, value]) => ({ key, value })),
                ...(c.health !== 'none'
                  ? {
                      healthcheck: {
                        status: c.health,
                        failingStreak: c.health === 'unhealthy' ? 3 : 0,
                        lastOutput: c.health === 'unhealthy' ? 'curl: (7) Failed to connect to localhost port 8000' : 'OK',
                        lastExitCode: c.health === 'unhealthy' ? 1 : 0,
                        lastCheckAt: new Date().toISOString(),
                      },
                    }
                  : {}),
                restartCount: c.restarts,
                ...(c.command ? { command: c.command } : {}),
                createdAt: new Date((c.startedAt ?? Date.now()) - HOUR).toISOString(),
              },
            }
          : { liveError: 'Docker no responde' }
        : {}),
      history,
      backupPlans: this.backupPlansOf(serverId, c.name),
      ...(dbEngine ? { dbEngine } : {}),
      actionsAvailable: entry.access.monitoring !== 'off' && !this.paused,
    };
  }

  /** Tasks that dump a database of this container (`access: 'docker'`, RF-33). */
  private backupPlansOf(serverId: string, name: string): ContainerDetailDto['backupPlans'] {
    return this.world.plans.flatMap((p) =>
      p.resource.serverId === serverId && p.source.kind === 'database' && p.source.access === 'docker' && p.source.container?.name === name
        ? [{ planId: p.resource.id, name: p.name, database: p.source.database }]
        : [],
    );
  }

  preview(groupId: string | null, selectors: SelectorDto[]): MembershipPreviewDto {
    const target = groupId ?? '__draft__';
    const proposed: MockGroup[] = this.groups.map((g) => (g.id === target ? { ...g, selectors } : g));
    if (!groupId) proposed.push({ id: target, name: 'draft', color: { kind: 'palette', color: 'identity-1' }, position: proposed.length, selectors });
    const name = (id: string) => this.world.servers.find((s) => s.id === id)?.name ?? '';
    const ref = (c: MockContainer, group?: string): ContainerRefDto => ({
      serverId: c.serverId,
      serverName: name(c.serverId),
      name: c.name,
      image: c.image,
      ...(group ? { groupId: group } : {}),
    });
    const out: MembershipPreviewDto = { members: [], entering: [], leaving: [], shadowed: [], unmatchedSelectors: [] };
    out.unmatchedSelectors = selectors.flatMap((s, i) => (this.containers.some((c) => matches(s, c)) ? [] : [i]));
    for (const c of this.containers) {
      const before = resolve(this.groups, c)?.group;
      const after = resolve(proposed, c)?.group;
      if (after === target) {
        out.members.push(ref(c, before));
        if (before !== target) out.entering.push(ref(c, before));
      } else {
        if (before === target) out.leaving.push(ref(c, after));
        if (selectors.some((s) => matches(s, c))) out.shadowed.push(ref(c, after));
      }
    }
    return out;
  }

  // --- Commands --------------------------------------------------------------------------

  private changed(...extra: string[][]): void {
    this.invalidated.emit({ keys: [['containers'], ['activity'], ...extra] });
  }

  private group(id: string): MockGroup {
    const g = this.groups.find((x) => x.id === id);
    if (!g) throw new EngineError('not_found');
    return g;
  }

  private nameTaken(name: string, except?: string): boolean {
    return this.groups.some((g) => g.id !== except && g.name.toLowerCase() === name.trim().toLowerCase());
  }

  createGroup(name: string, color?: IdentityColor, icon?: IconRef): string {
    if (!name.trim() || name.trim().length > 48) throw new EngineError('invalid_input');
    if (this.nameTaken(name)) throw new EngineError('name_taken');
    const id = `cgrp-${hexId(`${name}:${Date.now()}`).slice(0, 10)}`;
    this.groups.push({
      id,
      name: name.trim(),
      color: color ?? nextIdentityColor(this.groups.map((g) => ({ identity: { color: g.color } }))),
      ...(icon ? { icon } : {}),
      position: this.groups.length,
      selectors: [],
    });
    this.changed();
    return id;
  }

  renameGroup(groupId: string, name: string): void {
    if (!name.trim()) throw new EngineError('invalid_input');
    if (this.nameTaken(name, groupId)) throw new EngineError('name_taken');
    this.group(groupId).name = name.trim();
    this.changed();
  }

  changeAppearance(groupId: string, color: IdentityColor, icon?: IconRef): void {
    const g = this.group(groupId);
    g.color = color;
    if (icon) g.icon = icon;
    else delete g.icon;
    this.changed();
  }

  reorder(groupIds: string[]): void {
    if (groupIds.length !== this.groups.length) throw new EngineError('invalid_input');
    for (const g of this.groups) g.position = Math.max(0, groupIds.indexOf(g.id));
    this.changed();
  }

  setSelectors(groupId: string, selectors: SelectorDto[]): void {
    for (const [i, s] of selectors.entries()) {
      if (selectors.slice(0, i).some((o) => sameSelector(o, s))) throw new EngineError('invalid_input');
      if (s.kind === 'pattern' && !s.name && !s.image) throw new EngineError('invalid_input');
    }
    this.group(groupId).selectors = selectors;
    this.changed();
  }

  move(target: ContainerTargetDto, groupId: string | null): MoveOutcomeDto {
    const members = this.containers.filter(
      (c) => c.serverId === target.serverId && (target.kind === 'container' ? c.name === target.name : c.project === target.project),
    );
    const first = members[0];
    if (!first) throw new EngineError('not_found');
    for (const g of this.groups) {
      g.selectors = g.selectors.filter((s) => {
        if (!isExact(s)) return true;
        if (target.kind === 'project') {
          if ((s.kind === 'composeProject' || s.kind === 'composeService') && s.serverId === target.serverId && s.project === target.project) return false;
        }
        return !members.some((c) => matches(s, c));
      });
    }
    if (groupId) {
      const g = this.group(groupId);
      const selector: SelectorDto =
        target.kind === 'project'
          ? { kind: 'composeProject', serverId: target.serverId, project: target.project }
          : first.project && first.service
            ? { kind: 'composeService', serverId: first.serverId, project: first.project, service: first.service }
            : { kind: 'container', serverId: first.serverId, name: first.name };
      if (!g.selectors.some((s) => sameSelector(s, selector))) g.selectors.push(selector);
    }
    this.changed();
    const winner = resolve(this.groups, first);
    if (!winner || winner.group === groupId) return {};
    const g = this.group(winner.group);
    const pattern = g.selectors.find((s) => s.kind === 'pattern' && matches(s, first));
    return {
      shadowedBy: {
        groupId: g.id,
        groupName: g.name,
        pattern: pattern?.kind === 'pattern' ? [pattern.name, pattern.image ? `imagen ${pattern.image}` : null].filter(Boolean).join(' · ') : '',
      },
    };
  }

  deleteGroup(groupId: string): void {
    this.group(groupId);
    this.groups = this.groups.filter((g) => g.id !== groupId).sort((a, b) => a.position - b.position);
    this.groups.forEach((g, i) => (g.position = i));
    this.changed();
  }

  setMonitoring(serverId: string, mode: MonitoringMode): void {
    const server = this.world.servers.find((s) => s.id === serverId);
    const access = server ? this.docker(server) : undefined;
    if (!server || !access) throw new EngineError('not_found');
    access.monitoring = mode;
    if (mode !== 'off') this.observedAt.set(serverId, Date.now());
    this.emitConnections();
    this.changed(['servers']);
  }

  setPaused(paused: boolean): void {
    this.paused = paused;
    this.emitConnections();
    this.changed();
  }

  watch(serverIds: string[]): void {
    this.watched = new Set(serverIds);
    this.emitConnections();
  }

  history10(serverId: string): MetricsSeriesDto[] {
    return this.containers
      .filter((c) => c.serverId === serverId)
      .flatMap((c) => {
        const s = this.series.get(c.id);
        return s?.length ? [{ id: c.id, sampledAt: s.map((x) => new Date(x.at).toISOString()), samples: s.map((x) => x.m) }] : [];
      });
  }

  private emitConnections(): void {
    for (const { server, access } of this.dockerServers()) {
      const seed = this.seeds.get(server.id);
      const watching = this.watched.has(server.id);
      const status: ConnectionStatus =
        access.monitoring === 'off' || this.paused
          ? 'off'
          : seed?.reachability && (watching || access.monitoring === 'always')
            ? 'unreachable'
            : server.health === 'offline' && (watching || access.monitoring === 'always')
              ? 'unreachable'
              : watching || access.monitoring === 'always'
                ? 'live'
                : 'idle';
      const key = `${status}:${watching}`;
      if (this.status.get(server.id) === key) continue;
      this.status.set(server.id, key);
      this.connection.emit({
        serverId: server.id,
        status,
        ...(status === 'unreachable' ? { reason: seed?.reachability?.reason ?? 'network' } : {}),
        ...(status === 'live' ? { intervalMs: watching ? SAMPLE_MS : 60_000, engine: { version: '27.3.1', cpus: 8, memoryBytes: 32 * 1024 ** 3, viaCli: false } } : {}),
      });
    }
  }

  private sample(c: MockContainer, now: number): ContainerMetricsDto {
    const r = this.random;
    const t = now / 1000;
    const wave = Math.sin(t / 7 + c.name.length) * 0.25 + Math.sin(t / 2.3 + c.id.charCodeAt(0)) * 0.12;
    const cpu = Math.max(0, c.cpu * (1 + wave) + (r() - 0.5) * c.cpu * 0.2);
    const mem = Math.max(0, c.memMiB * (1 + wave * 0.05) * 1024 * 1024);
    const net = Math.max(0, c.netKBps * 1000 * (1 + wave + (r() - 0.5) * 0.4));
    return {
      id: c.id,
      cpuPercent: Math.round(cpu * 10) / 10,
      memoryBytes: Math.round(mem),
      ...(c.memLimitMiB ? { memoryLimitBytes: c.memLimitMiB * 1024 * 1024 } : {}),
      netRxBps: Math.round(net),
      netTxBps: Math.round(net * 0.35),
      blockReadBps: Math.round(c.cpu * 900 * (r() + 0.2)),
      blockWriteBps: Math.round(c.cpu * 1400 * (r() + 0.2)),
    };
  }

  /** Every 2 s: the metrics of the watched, live servers. */
  tick(now: number): void {
    if (now - this.lastSample < SAMPLE_MS) return;
    this.lastSample = now;
    for (const { server, access } of this.dockerServers()) {
      if (!this.watched.has(server.id) || !this.live(server, access)) continue;
      const running = this.containers.filter((c) => c.serverId === server.id && (c.state === 'running' || c.state === 'restarting'));
      const containers = running.map((c) => {
        const m = this.sample(c, now);
        const list = [...(this.series.get(c.id) ?? []), { at: now, m }].filter((x) => now - x.at <= WINDOW_MS);
        this.series.set(c.id, list);
        return m;
      });
      this.observedAt.set(server.id, now);
      this.metrics.emit({ serverId: server.id, sampledAt: new Date(now).toISOString(), containers });
    }
  }

  /** Fills 10 minutes of samples (captures and tests). */
  warmUp(now: number): void {
    for (let t = now - WINDOW_MS + SAMPLE_MS; t <= now; t += SAMPLE_MS) {
      for (const c of this.containers) {
        if (c.state !== 'running' && c.state !== 'restarting') continue;
        const list = this.series.get(c.id) ?? [];
        list.push({ at: t, m: this.sample(c, t) });
        this.series.set(c.id, list);
      }
    }
  }

  // --- Phase 3: actions, logs, history and database containers (RF-32, RF-33) --------------

  /** A backup of the server is running (set by the backend): an action waits for it. */
  serverBusy: (serverId: string) => boolean = () => false;
  /** How long an action takes in the mock (a short "working" moment). */
  actionDelayMs = 400;
  /** The credentials of `SetContainerDbCredentials` (the keychain; never shown). */
  private credentials = new Map<string, { user: string }>();

  /** The activity log (category `containers`): actions and opened logs, never their content. */
  private audit(serverId: string, message: string, now: number): void {
    const entry: ActivityDto = { id: (this.world.activity.at(-1)?.id ?? 0) + 1, ts: new Date(now).toISOString(), category: 'containers', level: 'info', serverId, message };
    this.world.activity.push(entry);
  }

  private located(serverId: string, containerId: string): { c: MockContainer; server: MockServer; access: DockerAccessConfigDto } {
    const c = this.containers.find((x) => x.serverId === serverId && x.id === containerId);
    const entry = this.dockerServers().find((d) => d.server.id === serverId);
    if (!c || !entry) throw new EngineError('not_found');
    return { c, ...entry };
  }

  private requireActions(access: DockerAccessConfigDto): void {
    if (access.monitoring === 'off' || this.paused) throw new BackendError('container_monitoring_off', 'errors.conflict.containerMonitoringOff');
  }

  /** `RunContainerAction`: confirmed with the container name; waits for a running backup of the server. */
  runAction(serverId: string, containerId: string, action: ContainerAction, confirmation: string): Promise<ContainerActionResultDto> {
    return new Promise((resolve, reject) => {
      try {
        const { c, server, access } = this.located(serverId, containerId);
        this.requireActions(access);
        if (confirmation.trim() !== c.name) throw new BackendError('validation', 'errors.validation.containerActionNotConfirmed');
        const wait = this.serverBusy(serverId) ? this.actionDelayMs + 2_600 : this.actionDelayMs;
        setTimeout(() => {
          try {
            resolve(this.apply(c, server, action, Date.now()));
          } catch (error) {
            reject(error instanceof Error ? error : new Error(String(error)));
          }
        }, wait);
      } catch (error) {
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  private apply(c: MockContainer, server: MockServer, action: ContainerAction, now: number): ContainerActionResultDto {
    const running = c.state === 'running' || c.state === 'restarting';
    if ((action === 'start' && running) || (action === 'stop' && !running && c.state !== 'paused')) return { outcome: 'alreadyInState' };
    if (action === 'stop') {
      c.state = 'exited';
      c.exitCode = 0;
      c.oomKilled = false;
      c.restartLoop = false;
      delete c.startedAt;
    } else {
      c.state = 'running';
      if (action === 'restart') c.restarts += 1;
      delete c.exitCode;
      c.oomKilled = false;
      c.restartLoop = false;
      c.startedAt = now;
      if (c.health !== 'none') c.health = 'starting';
    }
    c.changedAt = now;
    this.observedAt.set(server.id, now);
    const verb = action === 'stop' ? 'detenido' : action === 'start' ? 'arrancado' : 'reiniciado';
    const message = `\`${c.name}\` (${server.name}) ${verb} desde Arka`;
    this.history.push({ serverId: server.id, name: c.name, ts: now, level: 'info', message });
    this.audit(server.id, message, now);
    this.changed();
    return { outcome: 'done' };
  }

  /** `OpenContainerLogs`: the last `tail` lines, then (with `follow`) a new one every ~700 ms. */
  openLogs(
    serverId: string,
    containerId: string,
    options: ContainerLogsOptions,
    onChunk: (chunk: ContainerLogChunk) => void,
    onEnd: (end: ContainerLogsEndDto) => void,
  ): Promise<ContainerLogsHandle> {
    return new Promise((resolve, reject) => {
      try {
        const { c, server, access } = this.located(serverId, containerId);
        this.requireActions(access);
        this.audit(server.id, `Logs de \`${c.name}\` (${server.name}) abiertos desde Arka`, Date.now());
        this.invalidated.emit({ keys: [['activity']] });
        const tail = Math.max(1, Math.min(5_000, Math.round(options.tail)));
        const now = Date.now();
        const line = (seq: number, at: number): ContainerLogChunk => {
          const l = logLine(c.image, c.name, seq);
          return { stream: l.stream, text: `${options.timestamps ? stamp(at) : ''}${l.text}\n` };
        };
        let seq = 10_000;
        let ended = false;
        let timer: ReturnType<typeof setInterval> | null = null;
        const end = (e: ContainerLogsEndDto) => {
          if (ended) return;
          ended = true;
          if (timer) clearInterval(timer);
          onEnd(e);
        };
        const logsId = `logs-${hexId(`${containerId}:${now}:${Math.random()}`).slice(0, 12)}`;
        resolve({ logsId, close: () => Promise.resolve(end({ reason: 'closed' })) });
        setTimeout(() => {
          if (ended) return;
          // The tail in a few chunks, grouped by stream (as Docker multiplexes them).
          let batch: ContainerLogChunk | null = null;
          for (let i = 0; i < tail; i++) {
            const l = line(seq - tail + i, now - (tail - i) * 2_500);
            if (batch && batch.stream === l.stream && batch.text.length < 4_096) batch.text += l.text;
            else {
              if (batch) onChunk(batch);
              batch = { ...l };
            }
          }
          if (batch) onChunk(batch);
          if (!options.follow) {
            end({ reason: 'finished' });
            return;
          }
          timer = setInterval(() => onChunk(line(seq++, Date.now())), 700);
        }, 60);
      } catch (error) {
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  /** `GetContainerMetricsHistory`: by name; only running containers of monitored servers have points. */
  metricsHistory(serverId: string, name: string, range: MetricsHistoryRange, now = Date.now()): MetricsHistoryDto {
    const entry = this.dockerServers().find((d) => d.server.id === serverId);
    const c = this.containers.find((x) => x.serverId === serverId && x.name === name);
    if (!entry || !c) throw new EngineError('not_found');
    const running = c.state === 'running' || c.state === 'restarting';
    if (!running || entry.access.monitoring === 'off') return { range, resolution: range === '24h' ? 'minute' : 'hour', points: [] };
    return metricsHistory(
      { name, cpu: c.cpu, memMiB: c.memMiB, ...(c.memLimitMiB ? { memLimitMiB: c.memLimitMiB } : {}), netKBps: c.netKBps, monitoring: entry.access.monitoring === 'always' ? 'always' : 'onDemand' },
      range,
      now,
    );
  }

  /** `ListContainerDatabases`: tests the login through `docker exec` (nothing is stored). */
  listDatabases(serverId: string, name: string, engine: ContainerDbEngine, user: string, password: string): ContainerDatabaseDto[] {
    const c = this.containers.find((x) => x.serverId === serverId && x.name === name);
    if (!c) throw new EngineError('not_found');
    // The real backend: `validation` for a wrong engine, `connector` with the engine's message.
    if (dbEngineOf(c.image) !== engine) throw new BackendError('validation', 'errors.validation.containerNotDatabase');
    if (c.state !== 'running' && c.state !== 'restarting') {
      throw new BackendError('connector', undefined, `Error response from daemon: container ${c.id.slice(0, 12)} is not running`);
    }
    if (!user.trim() || !password || password === 'wrong') {
      throw new BackendError(
        'connector',
        undefined,
        engine === 'postgres'
          ? `psql: error: connection to server on socket "/var/run/postgresql/.s.PGSQL.5432" failed: FATAL:  password authentication failed for user "${user.trim()}"`
          : `ERROR 1045 (28000): Access denied for user '${user.trim()}'@'localhost' (using password: YES)`,
      );
    }
    return databasesOf(name, engine);
  }

  /** `SetContainerDbCredentials`: the password goes to the keychain (here: forgotten). */
  setDbCredentials(serverId: string, name: string, user: string, password: string): void {
    if (!this.containers.some((x) => x.serverId === serverId && x.name === name)) throw new EngineError('not_found');
    if (!user.trim() || !password) throw new EngineError('invalid_input');
    this.credentials.set(`${serverId}/${name}`, { user: user.trim() });
  }
}
