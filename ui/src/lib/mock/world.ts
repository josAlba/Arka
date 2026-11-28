/**
 * In-memory "backend state" of the mock: what the real app keeps in SQLite and
 * in the read models. Only the mock engine (and the scenario builder) mutate it.
 */
import type {
  AccessConfigDto,
  ActivityDto,
  AppearanceDto,
  BackupOptionsDto,
  BreakdownItemDto,
  LineState,
  MacModel,
  ResourceNodeDto,
  RetentionPolicyDto,
  RunPhaseDto,
  RunState,
  ScheduleDto,
  ServerNodeDto,
  SettingsDto,
  SourceDto,
  VersionDto,
} from '../contracts';

export type ResourceCore = Omit<
  ResourceNodeDto,
  'lineState' | 'activeRunId' | 'versionsKept' | 'storedBytes' | 'scheduleLabel' | 'versionsMax' | 'identity'
>;

export interface MockPlan {
  resource: ResourceCore;
  name: string;
  source: SourceDto;
  schedule: ScheduleDto;
  /** Anchor of interval schedules (fires at anchor + k·interval). */
  anchor: number;
  retention: RetentionPolicyDto;
  options: BackupOptionsDto;
  createdAt: string;
  /** `RetentionQuotaExceeded` was raised by the last retention pass. */
  quotaExceeded: boolean;
  /** Newest first. Deleted versions stay as history. */
  versions: VersionDto[];
  breakdown: BreakdownItemDto[];
  /** Pre-formatted contents of a version ("42 tablas · 1,8 M filas"). */
  contentsLabel: string;
  /** Average throughput of a run of this plan. */
  throughputBps: number;
  /** Compression ratio (stored / original). */
  ratio: number;
  /** Typical period between copies ("stale" = older than 2×). */
  intervalMs: number;
  /** Probability that a run of this plan fails. */
  failRate: number;
  /** Sample items shown as `currentItem` while copying. */
  itemSamples: string[];
}

export interface MockServer extends Omit<ServerNodeDto, 'identity'> {
  /** Own colour and icon (SDD §6.10.1); the identity is resolved on output. */
  appearance?: AppearanceDto;
  accessConfigs: AccessConfigDto[];
  lastCheckedAt?: string;
  /** Version string a `TestAccess` reports per protocol. */
  versions: Partial<Record<AccessConfigDto['kind'], string>>;
}

export interface MockRun {
  runId: string;
  planId: string;
  serverId: string;
  trigger: VersionDto['trigger'];
  state: RunState;
  attempt: number;
  startedAt: number;
  endedAt?: number;
  phases: RunPhaseDto[];
  versionId?: string;
  error?: string;
  warnings: number;
}

export interface MockLocal {
  hostName: string;
  model: MacModel;
  repositoryPath: string;
  mounted: boolean;
  totalBytes: number;
  /** Bytes used on the volume by everything that is not Arka. */
  otherBytes: number;
}

/** A server group (`server_groups`); membership lives in `MockServer.groupId`. */
export interface MockGroup {
  id: string;
  name: string;
  /** Own colour (absent = the accent) and icon. */
  appearance: AppearanceDto;
  /** 0-based, consecutive. */
  position: number;
}

export interface MockWorld {
  local: MockLocal;
  /** Server groups, by position. */
  groups: MockGroup[];
  servers: MockServer[];
  plans: MockPlan[];
  /** Deleted tasks: their versions stay in the copies log. */
  deletedPlans: MockPlan[];
  /** Finished and running runs, oldest first. */
  runs: MockRun[];
  /** Activity journal, oldest first. */
  activity: ActivityDto[];
  settings: SettingsDto;
  /** Trusted SSH host keys (TOFU): "host:port" → fingerprint. */
  knownHosts: Record<string, string>;
  /** Uploaded images (`images`): id → `data:` URL and content key (deduplication). */
  images: Record<string, { url: string; key: string; createdAt: number }>;
  bootedAt: number;
  /**
   * Versions made before the version index existed (SDD §12.3): decided once, when the story
   * is built ([`markPreIndexVersions`]), never by comparing with today's date later.
   */
  unindexedVersions?: string[];
}

export const MINUTE = 60_000;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

/** Versions newer than this have an index (older ones predate the feature). */
export const INDEX_DAYS = 30;

/**
 * Tasks whose history predates the index on purpose (the paused legacy app): the oldest half
 * of their versions never has one and the newest half always has, whatever today's date is.
 * Their weekly runs (and a manual one) fall on either side of a 30-day cutoff depending on
 * the weekday, so a cutoff cannot decide it.
 */
export const PRE_INDEX_PLANS: readonly string[] = ['plan-legacy'];

/**
 * Marks which versions of a freshly built story have no index: those older than
 * `INDEX_DAYS` at `now` and, for `PRE_INDEX_PLANS`, exactly the oldest half of the versions it
 * keeps. Versions made later, while the mock runs, always have one.
 */
export function markPreIndexVersions(world: MockWorld, now: number): void {
  const cutoff = now - INDEX_DAYS * DAY;
  const out = new Set<string>();
  for (const plan of [...world.plans, ...world.deletedPlans]) {
    if (PRE_INDEX_PLANS.includes(plan.resource.id)) {
      const kept = plan.versions
        .filter((v) => v.status !== 'deleted')
        .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
      const old = kept.length < 2 ? kept.length : Math.floor(kept.length / 2);
      for (const v of kept.slice(0, old)) out.add(v.id);
      continue;
    }
    for (const v of plan.versions) if (Date.parse(v.createdAt) < cutoff) out.add(v.id);
  }
  world.unindexedVersions = [...out];
}

export function availableVersions(plan: MockPlan): VersionDto[] {
  return plan.versions.filter((v) => v.status === 'available');
}

export function storedBytes(plan: MockPlan): number {
  return availableVersions(plan).reduce((sum, v) => sum + v.storedSize, 0);
}

/** Cap shown as "6/7": keep-last, or the sum of the GFS quotas. */
export function retentionCap(policy: RetentionPolicyDto): number | undefined {
  if (policy.keepLast !== undefined && policy.gfs === undefined && policy.keepWithinDays === undefined) return policy.keepLast;
  if (policy.gfs && policy.keepLast === undefined && policy.keepWithinDays === undefined) {
    const g = policy.gfs;
    return g.daily + g.weekly + g.monthly + g.yearly;
  }
  return undefined;
}

/**
 * How the (simulated) backend projects a plan into a line state — SDD §14.3.
 * The UI never computes this: it reads `ResourceNodeDto.lineState`.
 */
export function deriveLineState(
  plan: MockPlan,
  server: Pick<ServerNodeDto, 'health'>,
  hasActiveRun: boolean,
  now: number,
): LineState {
  const r = plan.resource;
  if (hasActiveRun) return 'copying';
  if (!r.enabled) return 'disabled';
  if (r.lastRun?.outcome === 'failed') return 'error';
  if (server.health === 'offline') return 'offline';
  const stale = r.lastRun ? now - Date.parse(r.lastRun.at) > 2 * plan.intervalMs : false;
  const damaged = plan.versions.some((v) => v.status === 'corrupt' || v.status === 'missing');
  if (plan.quotaExceeded || r.lastRun?.outcome === 'warnings' || stale || damaged) return 'warning';
  const nextSoon = r.nextRunAt ? Date.parse(r.nextRunAt) - now < 5 * MINUTE : false;
  if (!r.lastRun || nextSoon) return 'pending';
  return 'healthy';
}

export function accessesOf(server: MockServer): ServerNodeDto['accesses'] {
  return server.accessConfigs.map((a) => a.kind);
}
