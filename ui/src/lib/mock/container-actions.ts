/**
 * Phase 3 of the Containers tab in the mock (RF-32, RF-33): deterministic fake logs, the
 * aggregated metrics history (24 h of minutes, 7 / 30 days of hours) and the databases a
 * database container would list through `docker exec`. Pure generators: `MockContainers`
 * owns the state.
 */
import type {
  ContainerDatabaseDto,
  ContainerDbEngine,
  ContainerLogChunk,
  MetricsHistoryDto,
  MetricsHistoryRange,
  MetricsPointDto,
} from '../contracts-containers';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** FNV-1a: a stable number from a text (the same container, the same story). */
export function hashOf(text: string): number {
  let h = 0x811c9dc5;
  for (const ch of text) h = Math.imul(h ^ ch.charCodeAt(0), 16777619) >>> 0;
  return h;
}

/** A pseudo-random value in [0, 1) for a key and an index (deterministic). */
function noise(seed: number, i: number): number {
  let x = (seed ^ Math.imul(i + 1, 0x9e3779b1)) >>> 0;
  x = Math.imul(x ^ (x >>> 16), 0x85ebca6b) >>> 0;
  x = Math.imul(x ^ (x >>> 13), 0xc2b2ae35) >>> 0;
  return ((x ^ (x >>> 16)) >>> 0) / 4294967296;
}

/** The database engine of an image (`mysql:8.4`, `bitnami/mariadb`, `postgres:16`). */
export function dbEngineOf(image: string): ContainerDbEngine | undefined {
  const name = (image.split(':')[0] ?? '').split('/').at(-1) ?? '';
  if (/^(mysql|mariadb|percona)/.test(name)) return 'mysql';
  if (/^(postgres|postgis|timescaledb)/.test(name)) return 'postgres';
  return undefined;
}

// --- Logs ------------------------------------------------------------------------------------

type LogKind = 'nginx' | 'mysql' | 'postgres' | 'node' | 'generic';

function logKind(image: string): LogKind {
  const engine = dbEngineOf(image);
  if (engine) return engine;
  if (/nginx|traefik|apache|caddy/.test(image)) return 'nginx';
  if (/api|node|shop/.test(image)) return 'node';
  return 'generic';
}

const PATHS = ['/', '/api/products?page=2', '/api/cart', '/static/app.4f2c.js', '/healthz', '/api/orders/18273', '/login', '/favicon.ico'];
const AGENTS = ['Mozilla/5.0 (Macintosh)', 'curl/8.5.0', 'Prometheus/2.55.0', 'Go-http-client/1.1'];

/** One log line (stream and text, without the newline) at a sequence number. */
export function logLine(image: string, name: string, seq: number): ContainerLogChunk {
  const seed = hashOf(`${name}/${image}`);
  const r = (k: number) => noise(seed + k, seq);
  const pick = <T>(list: readonly T[], k: number): T => list[Math.floor(r(k) * list.length) % list.length] as T;
  const kind = logKind(image);
  const err = r(1) < (kind === 'node' && name.includes('api') ? 0.22 : 0.08);
  switch (kind) {
    case 'nginx': {
      if (err) return { stream: 'stderr', text: `[warn] 29#29: *${1000 + seq} upstream response is buffered to a temporary file, client: 10.0.0.${Math.floor(r(2) * 250)}` };
      const status = r(3) < 0.9 ? 200 : pick([301, 304, 404, 499, 502], 4);
      return {
        stream: 'stdout',
        text: `10.0.0.${Math.floor(r(2) * 250)} - - "GET ${pick(PATHS, 5)} HTTP/1.1" ${status} ${Math.floor(r(6) * 48_000)} "-" "${pick(AGENTS, 7)}"`,
      };
    }
    case 'mysql':
      if (err) return { stream: 'stderr', text: `[Warning] [MY-010055] [Server] IP address '10.0.0.${Math.floor(r(2) * 250)}' could not be resolved: Name or service not known` };
      return {
        stream: 'stdout',
        text: pick(
          [
            `[Note] [MY-010914] [Server] Aborted connection ${4000 + seq} to db: 'shop' user: 'app' host: '10.0.0.8' (Got an error reading communication packets).`,
            `[System] [MY-013172] [Server] Received SHUTDOWN from user <via user signal>. Shutting down mysqld (Version: 8.4.3).`,
            `[Note] [MY-012487] [InnoDB] DDL log recovery : begin`,
            `[Note] [MY-010931] [Server] /usr/sbin/mysqld: ready for connections. Version: '8.4.3'  socket: '/var/run/mysqld/mysqld.sock'  port: 3306`,
            `[Note] [MY-011953] [InnoDB] Page cleaner took ${Math.floor(r(8) * 4000)}ms to flush 1200 and evict 0 pages`,
          ],
          5,
        ),
      };
    case 'postgres':
      if (err) return { stream: 'stderr', text: `ERROR:  duplicate key value violates unique constraint "orders_pkey"` };
      return { stream: 'stdout', text: pick(['LOG:  checkpoint starting: time', `LOG:  checkpoint complete: wrote ${Math.floor(r(8) * 900)} buffers`, 'LOG:  database system is ready to accept connections'], 5) };
    case 'node':
      if (err) return { stream: 'stderr', text: pick(['Error: connect ECONNREFUSED 10.0.0.12:3306', '    at TCPConnectWrap.afterConnect [as oncomplete] (node:net:1607:16)', 'UnhandledPromiseRejection: Timeout acquiring a connection'], 5) };
      return { stream: 'stdout', text: `{"level":"info","msg":"request completed","method":"GET","url":"${pick(PATHS, 5)}","status":200,"ms":${Math.floor(r(6) * 180)}}` };
    case 'generic':
      if (err) return { stream: 'stderr', text: `level=warn msg="slow operation" took=${Math.floor(r(6) * 900)}ms` };
      return { stream: 'stdout', text: `level=info msg="tick" n=${seq}` };
  }
}

/** Docker's `--timestamps` prefix (RFC 3339 with nanoseconds). */
export function stamp(at: number): string {
  return `${new Date(at).toISOString().replace('Z', '')}000000Z `;
}

// --- Metrics history ------------------------------------------------------------------------

export const RANGE_SPAN: Record<MetricsHistoryRange, number> = { '24h': DAY, '7d': 7 * DAY, '30d': 30 * DAY };
export const RANGE_STEP: Record<MetricsHistoryRange, number> = { '24h': MINUTE, '7d': HOUR, '30d': HOUR };

export interface LoadShape {
  name: string;
  cpu: number;
  memMiB: number;
  memLimitMiB?: number;
  netKBps: number;
  /** `always` keeps nearly everything; `onDemand` only while someone was looking. */
  monitoring: 'always' | 'onDemand';
}

/** Is there a point at this slot? `onDemand` leaves gaps (nobody watching). */
function present(shape: LoadShape, seed: number, slot: number, range: MetricsHistoryRange): boolean {
  if (shape.monitoring === 'always') {
    // A short outage (the server rebooted) somewhere in the window.
    const outage = range === '24h' ? [600, 640] : [100, 104];
    return slot < (outage[0] ?? 0) || slot >= (outage[1] ?? 0);
  }
  // Watched in blocks: roughly 60 % of the time.
  const block = range === '24h' ? Math.floor(slot / 45) : Math.floor(slot / 5);
  return noise(seed + 77, block) < 0.6;
}

/** Deterministic points with a daily wave (busier during the day), oldest first. */
export function metricsHistory(shape: LoadShape, range: MetricsHistoryRange, now: number): MetricsHistoryDto {
  const step = RANGE_STEP[range];
  const end = Math.floor(now / step) * step;
  const count = RANGE_SPAN[range] / step;
  const seed = hashOf(shape.name);
  const points: MetricsPointDto[] = [];
  for (let slot = 0; slot < count; slot++) {
    if (!present(shape, seed, slot, range)) continue;
    const at = end - (count - 1 - slot) * step;
    const hour = new Date(at).getHours() + new Date(at).getMinutes() / 60;
    const day = 0.55 + 0.45 * Math.sin(((hour - 9) / 24) * 2 * Math.PI);
    const n = noise(seed, slot);
    const cpuAvg = Math.max(0.1, shape.cpu * (0.5 + day) * (0.85 + n * 0.3));
    const cpuMax = Math.min(100 * 8, cpuAvg * (1.25 + noise(seed + 3, slot) * 0.8));
    const mem = shape.memMiB * 1024 * 1024 * (0.92 + 0.06 * day + n * 0.02);
    const net = shape.netKBps * 1000 * (0.3 + day) * (0.8 + noise(seed + 5, slot) * 0.4);
    points.push({
      at: new Date(at).toISOString(),
      samples: step === MINUTE ? 30 : 1800,
      cpuAvg: round1(cpuAvg),
      cpuMax: round1(cpuMax),
      memoryAvg: Math.round(mem),
      memoryMax: Math.round(mem * (1.02 + noise(seed + 9, slot) * 0.06)),
      ...(shape.memLimitMiB ? { memoryLimit: shape.memLimitMiB * 1024 * 1024 } : {}),
      netRxBps: Math.round(net),
      netTxBps: Math.round(net * 0.35),
      blockReadBps: Math.round(shape.cpu * 900 * (0.4 + day) * (0.5 + noise(seed + 11, slot))),
      blockWriteBps: Math.round(shape.cpu * 1400 * (0.4 + day) * (0.5 + noise(seed + 13, slot))),
    });
  }
  return { range, resolution: step === MINUTE ? 'minute' : 'hour', points };
}

function round1(v: number): number {
  return Math.round(v * 10) / 10;
}

// --- Databases ------------------------------------------------------------------------------

const MB = 1024 * 1024;

/** What `SHOW DATABASES` / `\l` would list (system schemas left out). */
export function databasesOf(name: string, engine: ContainerDbEngine): ContainerDatabaseDto[] {
  if (name.startsWith('shop')) {
    return [
      { name: 'shop', sizeBytes: 1_380 * MB },
      { name: 'shop_staging', sizeBytes: 212 * MB },
    ];
  }
  if (name.startsWith('crm')) return [{ name: 'crm', sizeBytes: 640 * MB }];
  return engine === 'postgres' ? [{ name: 'app', sizeBytes: 96 * MB }] : [{ name: 'app', sizeBytes: 54 * MB }];
}
