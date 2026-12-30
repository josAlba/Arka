/**
 * Simulation engine of the mock backend: launches copies, walks them through
 * the pipeline phases with a variable throughput, finishes them (sometimes with
 * a failure), applies each plan's retention policy, journals everything and
 * keeps the read models coherent. It also implements the commands and queries
 * of the Tasks, Servers, Registro and Settings screens.
 *
 * Pure with respect to time and randomness: `tick(now)` is driven from outside
 * (a 10 Hz interval in the browser, explicit calls in tests).
 */
import { platformWording } from '@/lib/platform';
import { dockerConfig, dockerTest, validDockerInput } from './docker-access';
import { transitOf } from './transit';
import type { AppNavigatePayload, AppNotificationPayload, NotificationKind } from '../contracts-ops';
import i18n from '../../i18n';
import type {
  AccessConfigDto,
  AccessInputDto,
  AccessTestResultDto,
  ActivityCursorDto,
  ActivityDto,
  ActivityPageDto,
  AppearanceDto,
  ActivityFilterDto,
  BrowseRequestDto,
  BrowseResultDto,
  DiagnosticsDto,
  FileSelectionPreviewDto,
  FileSelectionRequestDto,
  GroupRunResultDto,
  IconRef,
  IdentityColor,
  IdentityDto,
  LineState,
  PageDto,
  PageRequestDto,
  PlanDetailDto,
  PlanDto,
  PlanInputDto,
  PlanUpdateDto,
  ReadModelInvalidatedEvent,
  RepositoryStatusEvent,
  ResourceNodeDto,
  RetentionPolicyDto,
  RetentionPreviewDto,
  RetentionPreviewRequestDto,
  RunDetailDto,
  RunLogLineDto,
  RunOutcomeDto,
  RunOutcomeFilterDto,
  RunPhase,
  RunProgressDto,
  RunStateEvent,
  SourceDto,
  ScheduleDto,
  SchematicDto,
  ServerDto,
  ServerGroupDto,
  ServerHealthEvent,
  ServerInputDto,
  ServerNodeDto,
  SettingsDto,
  SettingsPatchDto,
  TestAccessInputDto,
  TrustHostKeyInputDto,
  UploadedImageDto,
  VersionDto,
  VersionFilterDto,
} from '../contracts';
import { ACCENT_HUE, hueOf, nextIdentityColor, shiftHue } from '@/design-system/identity';
import { ICON_LIBRARY } from '@/design-system/iconLibrary';
import { formatBytes, formatDuration, formatNumber } from '../format';
import { MAX_UPLOAD_BYTES, dataUrl, sniffImage } from './png';
import { describeRetention, validateRetention } from '../retention-format';
import { describeSchedule, firesBetween, typicalIntervalMs, validateSchedule } from '../schedule';
import { matchesActivity, matchesVersion, page } from './catalog';
import { UNGROUPED } from '../contracts';
import { Emitter } from './emitter';
import {
  ActivityLog,
  applyRetention,
  makeVersion,
  PHASE_ES,
  PHASES,
  ruleLabel,
  runFailedMessage,
  runStartedMessage,
  runSucceededMessage,
  TRIGGER_ES,
} from './history';
import { between, createRandom, hex, type Random } from './random';
import { evaluateRetention, simulateRetentionPreview } from '../retention';
import { DEFAULT_OPTIONS, failureMessage, hostKeyOf, nextRunAt, planFromSeed } from './scenario';
import { resolveTunnel } from '../tunnel';
import type { CoveredDatabaseDto, CoveringPlanDto, DatabaseAccessDto, DatabaseListDto, DbEngineKind } from '../contracts-databases';
import { filesBreakdown, listDatabases, listDirectory, listSqliteTables, listTables, previewFiles } from './sources';
import { mockNewSourceDatabases, mockNewSourceTables } from './new-sources';
import {
  availableVersions,
  DAY,
  deriveLineState,
  retentionCap,
  storedBytes,
  type MockPlan,
  type MockRun,
  type MockServer,
  type MockWorld,
} from './world';

export { PHASES } from './history';

/** Phases that move data (and therefore have a throughput). */
const DATA_FACTOR: Partial<Record<RunPhase, number>> = { extracting: 1, compressing: 0.72, verifying: 1.7 };

export function phaseAt(fraction: number): RunPhase {
  let acc = 0;
  for (const [phase, share] of PHASES) {
    acc += share;
    if (fraction < acc) return phase;
  }
  return 'cleanup';
}

export interface EngineOptions {
  random: Random;
  /** Max copies running at once (the auto-launcher keeps this many in stress mode). */
  maxConcurrent: number;
  /** Mean delay between automatic launches; 0 disables the auto-launcher. */
  autoEveryMs: number;
  /** Keep `maxConcurrent` copies always running (stress mode). */
  saturate: boolean;
  /** Wall-time bounds of a simulated run. */
  minRunMs: number;
  maxRunMs: number;
  /** Simulated IPC latency of commands/queries, in ms. */
  latencyMs: number;
}

export const DEFAULT_ENGINE_OPTIONS: Omit<EngineOptions, 'random'> = {
  maxConcurrent: 2,
  autoEveryMs: 24_000,
  saturate: false,
  minRunMs: 14_000,
  maxRunMs: 38_000,
  latencyMs: 40,
};

interface ActiveRun {
  record: MockRun;
  runId: string;
  planId: string;
  serverId: string;
  trigger: VersionDto['trigger'];
  startedAt: number;
  durationMs: number;
  fraction: number;
  phase: RunPhase;
  phaseStartedAt: number;
  throughputBps: number;
  wobble: number;
  failAt: number | null;
  cancelRequestedAt: number | null;
}

const CANCEL_DELAY_MS = 700;
/** Preparing of a files copy runs this much slower (a long walk of the source, SDD §10.4). */
const PREPARING_SLOWDOWN = 0.2;
/** Share of Preparing (`PHASES`). */
const PREPARING_SHARE = PHASES[0]?.[1] ?? 0.05;
/** Versions sent with a plan detail: all the live ones + the most recent ghosts. */
const DETAIL_GHOSTS = 24;
const PROBE_DELAY_MS = 1_500;

export class EngineError extends Error {}

/** "1 h", "2 h 30 min", "3 días" (as the backend writes it in the activity). */
function pauseSpan(ms: number): string {
  const minutes = Math.max(1, Math.round(ms / 60_000));
  if (minutes < 60) return `${minutes} min`;
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  if (h < 48) return m === 0 ? `${h} h` : `${h} h ${m} min`;
  return `${Math.round(minutes / 1440)} días`;
}

/** A custom hue is stored already shifted out of the reserved zones (as the backend does). */
function normalizeColor(color: IdentityColor): IdentityColor {
  return color.kind === 'custom' ? { kind: 'custom', hue: shiftHue(color.hue).hue } : color;
}

function sameAppearance(a: AppearanceDto, b: AppearanceDto): boolean {
  return JSON.stringify(a.color ?? null) === JSON.stringify(b.color ?? null) && JSON.stringify(a.icon ?? null) === JSON.stringify(b.icon ?? null);
}

/** Content key of an upload (FNV-1a over the bytes and their length). */
function contentKey(bytes: Uint8Array): string {
  let h = 2166136261;
  for (const b of bytes) h = Math.imul(h ^ b, 16777619);
  return `${(h >>> 0).toString(16)}-${bytes.length}`;
}

function uuidLike(random: () => number): string {
  const hexOf = (n: number) =>
    Array.from({ length: n }, () =>
      Math.floor(random() * 16)
        .toString(16),
    ).join('');
  return `${hexOf(8)}-${hexOf(4)}-7${hexOf(3)}-8${hexOf(3)}-${hexOf(12)}`;
}

const iso = (ms: number) => new Date(ms).toISOString();

function seedOf(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

const STATE_PRIORITY: readonly LineState[] = ['restoring', 'copying', 'error', 'offline', 'warning', 'pending', 'healthy', 'disabled'];

/** Most relevant state of a group (the backend's `aggregate_line_state`). */
function aggregateState(states: readonly LineState[]): LineState {
  let best = STATE_PRIORITY.length - 1;
  for (const s of states) best = Math.min(best, STATE_PRIORITY.indexOf(s));
  return STATE_PRIORITY[best] ?? 'disabled';
}

export class MockEngine {
  readonly progress = new Emitter<RunProgressDto[]>();
  readonly runState = new Emitter<RunStateEvent>();
  readonly health = new Emitter<ServerHealthEvent>();
  readonly repository = new Emitter<RepositoryStatusEvent>();
  readonly invalidated = new Emitter<ReadModelInvalidatedEvent>();
  /** `app://notification` and `app://navigate` (RF-21). */
  readonly appNotification = new Emitter<AppNotificationPayload>();
  readonly appNavigate = new Emitter<AppNavigatePayload>();
  /** Resources a restore writes into (`lib/mock/restore`): their line shows "Restaurando". */
  restoringPlans: () => ReadonlySet<string> = () => new Set();

  private readonly runs = new Map<string, ActiveRun>();
  private readonly options: EngineOptions;
  private readonly log: ActivityLog;
  private readonly probes = new Map<string, number>();
  private lastTick: number;
  private nextAutoAt: number;
  private nextHealthAt: number;

  constructor(
    private readonly world: MockWorld,
    options: Partial<EngineOptions> & { random: Random },
    now: number,
  ) {
    this.options = { ...DEFAULT_ENGINE_OPTIONS, ...options };
    this.lastTick = now;
    this.nextAutoAt = now + this.options.autoEveryMs * 0.6;
    this.nextHealthAt = now + 3_000;
    this.log = new ActivityLog(world);
  }

  get latencyMs(): number {
    return this.options.latencyMs;
  }

  /** An entry of the activity journal (the operations write through the same log). */
  journal(entry: Parameters<ActivityLog['add']>[0]): void {
    this.log.add(entry);
  }

  /** A system notification, when its kind is switched on in the settings (RF-21). */
  notify(kind: NotificationKind, payload: Omit<AppNotificationPayload, 'kind'>): void {
    const prefs = this.world.settings.notifications;
    if (prefs && !prefs[kind]) return;
    this.appNotification.emit({ kind, ...payload });
  }

  // =========================================================================
  // Execution commands
  // =========================================================================

  startRun(planId: string, trigger: VersionDto['trigger'], now: number, opts: { fraction?: number; fail?: boolean } = {}): string {
    const plan = this.plan(planId);
    const server = this.server(plan.resource.serverId);
    if (!plan.resource.enabled) throw new EngineError('plan_disabled');
    if (server.health === 'offline') throw new EngineError('server_offline');
    if (this.activeRunOf(planId)) throw new EngineError('already_running');

    const r = this.options.random;
    const size = plan.resource.sizeBytes ?? 1e9;
    const natural = (size / plan.throughputBps) * 1000 * 1.6;
    const durationMs = Math.min(this.options.maxRunMs, Math.max(this.options.minRunMs, natural));
    const willFail = opts.fail ?? r() < plan.failRate;
    const fraction = opts.fraction ?? 0;
    const startedAt = now - fraction * durationMs;
    const runId = `run-${hex(r, 10)}`;
    const record: MockRun = {
      runId,
      planId,
      serverId: server.id,
      trigger,
      state: 'running',
      attempt: trigger === 'retry' ? 2 : 1,
      startedAt,
      phases: [],
      warnings: 0,
    };
    // A run resumed mid-way (the opening scene) gets its past phases filled in.
    const phase = phaseAt(fraction);
    let t = startedAt;
    for (const [p, share] of PHASES) {
      if (p === phase) break;
      record.phases.push({ phase: p, startedAt: iso(t), durationMs: Math.round(share * durationMs), outcome: 'succeeded' });
      t += share * durationMs;
    }
    record.phases.push({ phase, startedAt: iso(t), durationMs: 0, outcome: 'running' });
    this.world.runs.push(record);
    const run: ActiveRun = {
      record,
      runId,
      planId,
      serverId: server.id,
      trigger,
      startedAt,
      durationMs,
      fraction,
      phase,
      phaseStartedAt: t,
      throughputBps: plan.throughputBps,
      wobble: r() * Math.PI * 2,
      failAt: willFail ? between(r, 0.12, 0.45) : null,
      cancelRequestedAt: null,
    };
    this.runs.set(runId, run);
    this.log.add({ at: now, category: 'run', level: 'info', serverId: server.id, planId, runId, message: runStartedMessage(plan, trigger) });
    this.emitState(run, 'queued');
    this.emitState(run, 'running');
    this.invalidate(planId, ['activity'], ['run', runId]);
    return runId;
  }

  cancelRun(runId: string, now: number): void {
    const run = this.runs.get(runId);
    if (!run) throw new EngineError('run_not_found');
    if (run.cancelRequestedAt !== null) return;
    run.cancelRequestedAt = now;
    run.record.state = 'cancelling';
    this.emitState(run, 'cancelling');
  }

  // =========================================================================
  // Tasks commands
  // =========================================================================

  setPlanEnabled(planId: string, enabled: boolean): void {
    const plan = this.plan(planId);
    if (plan.resource.enabled === enabled) return;
    plan.resource.enabled = enabled;
    const run = this.activeRunOf(planId);
    if (!enabled && run && run.cancelRequestedAt === null) run.cancelRequestedAt = this.lastTick;
    if (enabled) {
      const next = nextRunAt(plan, this.lastTick);
      if (next) plan.resource.nextRunAt = next;
    } else {
      delete plan.resource.nextRunAt;
    }
    this.audit(plan, `${enabled ? 'Tarea activada' : 'Tarea desactivada'}: ${plan.name}`);
    this.invalidate(planId, ['activity']);
  }

  createPlan(input: PlanInputDto, now: number): string {
    const server = this.server(input.serverId);
    this.validatePlan(input, now, server);
    if (!server.accessConfigs.some((a) => a.kind === input.source.access)) throw new EngineError('access_missing');
    const random = this.options.random;
    const id = `plan-${hex(random, 8)}`;
    const derived = this.deriveSource(server, input.source, input.options);
    const plan = planFromSeed(
      {
        id,
        name: input.name.trim(),
        serverId: server.id,
        source: input.source,
        schedule: input.schedule,
        anchor: now,
        retention: input.retention,
        options: input.options,
        enabled: input.enabled,
        createdAt: now,
        ...derived,
      },
      now,
    );
    if (plan.resource.enabled) {
      const next = nextRunAt(plan, now);
      if (next) plan.resource.nextRunAt = next;
    }
    this.world.plans.push(plan);
    this.audit(plan, `Tarea creada: ${plan.name}`, now);
    this.invalidate(id, ['activity'], ['servers']);
    return id;
  }

  updatePlan(planId: string, input: PlanUpdateDto, now: number): void {
    const plan = this.plan(planId);
    const server = this.server(plan.resource.serverId);
    // A files task may change its selection (SDD §6.3.2); the folder stays.
    const sel = input.fileSelection;
    const source: SourceDto =
      sel && plan.source.kind === 'files'
        ? { ...plan.source, include: [...sel.include], exclude: [...sel.exclude], respectArkaignore: sel.respectArkaignore, respectGitignore: sel.respectGitignore }
        : plan.source;
    this.validatePlan({ ...input, serverId: server.id, source }, now, server, planId);
    plan.source = source;
    const before = { ...plan.retention };
    const retentionChanged = JSON.stringify(before) !== JSON.stringify(input.retention);
    plan.name = input.name.trim();
    plan.schedule = input.schedule;
    // Without a mode the task keeps the one it had (`UpdatePlan`, ADR-013).
    plan.options =
      input.options.format === undefined && plan.options.format !== undefined
        ? { ...input.options, format: plan.options.format, ...(plan.options.fullReadEveryDays !== undefined ? { fullReadEveryDays: plan.options.fullReadEveryDays } : {}) }
        : input.options;
    plan.retention = input.retention;
    plan.intervalMs = typicalIntervalMs(input.schedule, now) ?? 7 * DAY;
    plan.ratio = ratioFor(plan.resource.kind, input.options);
    plan.anchor = now;
    if (plan.resource.enabled !== input.enabled) this.setPlanEnabled(planId, input.enabled);
    if (plan.resource.enabled) {
      const next = nextRunAt(plan, now);
      if (next) plan.resource.nextRunAt = next;
      else delete plan.resource.nextRunAt;
    }
    this.audit(plan, `Tarea editada: ${plan.name}`, now);
    if (retentionChanged) this.auditRetention(plan, before, now);
    this.invalidate(planId, ['activity']);
  }

  changeRetention(planId: string, policy: RetentionPolicyDto, now: number): void {
    const plan = this.plan(planId);
    if (validateRetention(policy).length > 0) throw new EngineError('invalid_retention');
    const before = { ...plan.retention };
    plan.retention = policy;
    this.auditRetention(plan, before, now);
    this.invalidate(planId, ['activity']);
  }

  duplicatePlan(planId: string, now: number): string {
    const plan = this.plan(planId);
    let name = `${plan.name} (copia)`;
    for (let i = 2; this.nameTaken(plan.resource.serverId, name); i++) name = `${plan.name} (copia ${i})`;
    return this.createPlan(
      {
        name,
        serverId: plan.resource.serverId,
        source: structuredClone(plan.source),
        schedule: structuredClone(plan.schedule),
        retention: structuredClone(plan.retention),
        options: { ...plan.options },
        enabled: false,
      },
      now,
    );
  }

  deletePlan(planId: string, now: number): void {
    const plan = this.plan(planId);
    if (this.activeRunOf(planId)) throw new EngineError('already_running');
    this.world.plans = this.world.plans.filter((p) => p !== plan);
    this.world.deletedPlans.push(plan);
    this.audit(plan, `Tarea eliminada: ${plan.name} (sus versiones se conservan)`, now);
    this.invalidate(planId, ['activity'], ['servers'], ['versions']);
  }

  // =========================================================================
  // Catalog commands
  // =========================================================================

  pinVersion(versionId: string, pinned: boolean): void {
    const { plan, version } = this.version(versionId);
    if (version.status === 'deleted') throw new EngineError('version_deleted');
    if (version.status !== 'available') throw new EngineError('version_unavailable');
    if (version.pinned === pinned) return;
    version.pinned = pinned;
    this.log.add({
      at: this.lastTick,
      category: 'config',
      level: 'info',
      serverId: plan.resource.serverId,
      planId: plan.resource.id,
      versionId,
      message: `${pinned ? 'Versión protegida' : 'Protección retirada'}: ${version.file} de ${plan.name}`,
    });
    this.invalidate(plan.resource.id, ['activity'], ['versions']);
  }

  deleteVersion(versionId: string, now: number): void {
    const { plan, version } = this.version(versionId);
    if (version.status === 'deleted') throw new EngineError('version_deleted');
    if (version.pinned) throw new EngineError('version_pinned');
    const newest = availableVersions(plan)[0];
    if (newest?.id === versionId) throw new EngineError('version_latest');
    version.status = 'deleted';
    version.deletedReason = 'Eliminada a mano';
    this.log.add({
      at: now,
      category: 'retention',
      level: 'info',
      serverId: plan.resource.serverId,
      planId: plan.resource.id,
      versionId,
      message: `Eliminada ${version.file} (${formatBytes(version.storedSize, 'es')}) · a mano`,
    });
    this.invalidate(plan.resource.id, ['activity'], ['versions']);
    this.emitRepository();
  }

  // =========================================================================
  // Inventory commands
  // =========================================================================

  registerServer(input: ServerInputDto, now: number): string {
    this.validateServer(input);
    const random = this.options.random;
    const slug = input.name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-');
    const id = `srv-${slug}-${hex(random, 4)}`;
    const server: MockServer = {
      id,
      name: input.name.trim(),
      host: input.host.trim(),
      health: 'unknown',
      accesses: [],
      accessConfigs: input.accesses.map((a) => this.toConfig(input.host.trim(), a, undefined, input.accesses.find((x) => x.kind === 'sftp'))),
      versions: { mysql: 'MySQL 8.4.3', sftp: 'OpenSSH_9.6p1', local: 'macOS 26 · APFS' },
    };
    server.accesses = server.accessConfigs.map((a) => a.kind);
    if (input.groupId) {
      this.group(input.groupId);
      server.groupId = input.groupId;
    }
    this.world.servers.push(server);
    this.probes.set(id, now + PROBE_DELAY_MS);
    this.log.add({ at: now, category: 'config', level: 'info', serverId: id, message: `Servidor añadido: ${server.name} (${server.host})` });
    this.invalidated.emit({ keys: [['schematic'], ['servers'], ['serverGroups'], ['activity']] });
    return id;
  }

  updateServer(serverId: string, input: ServerInputDto, now: number): void {
    const server = this.server(serverId);
    this.validateServer(input, serverId);
    const kinds = new Set<string>(input.accesses.map((a) => a.kind));
    for (const plan of this.world.plans) {
      if (plan.resource.serverId === serverId && !kinds.has(plan.source.access)) throw new EngineError('access_in_use');
    }
    const hostChanged = server.host !== input.host.trim();
    server.name = input.name.trim();
    server.host = input.host.trim();
    server.accessConfigs = input.accesses.map((a) =>
      this.toConfig(server.host, a, server.accessConfigs.find((c) => c.kind === a.kind), input.accesses.find((x) => x.kind === 'sftp')),
    );
    server.accesses = server.accessConfigs.map((a) => a.kind);
    for (const p of [...this.world.plans, ...this.world.deletedPlans]) {
      if (p.resource.serverId !== serverId) continue;
      for (const v of p.versions) v.serverName = server.name;
    }
    if (hostChanged) {
      server.health = 'unknown';
      delete server.latencyMs;
      this.probes.set(serverId, now + PROBE_DELAY_MS);
    }
    this.log.add({ at: now, category: 'config', level: 'info', serverId, message: `Servidor editado: ${server.name} (${server.host})` });
    if (input.groupId !== undefined && (input.groupId ?? undefined) !== server.groupId) this.moveServerToGroup(serverId, input.groupId, now);
    this.invalidated.emit({ keys: [['schematic'], ['servers'], ['activity'], ['plans']] });
  }

  removeServer(serverId: string, now: number): void {
    const server = this.server(serverId);
    if (this.world.plans.some((p) => p.resource.serverId === serverId)) throw new EngineError('server_has_plans');
    this.world.servers = this.world.servers.filter((s) => s !== server);
    this.log.add({ at: now, category: 'config', level: 'info', serverId, message: `Servidor eliminado: ${server.name}` });
    this.invalidated.emit({ keys: [['schematic'], ['servers'], ['activity']] });
  }

  // =========================================================================
  // Server groups (SDD §6.10)
  // =========================================================================

  createServerGroup(name: string, color: IdentityColor | undefined, now: number): string {
    const trimmed = this.validGroupName(name);
    const id = `grp-${trimmed.toLowerCase().normalize('NFD').replace(/[^a-z0-9]+/g, '-')}-${hex(this.options.random, 3)}`;
    const picked = color ? normalizeColor(color) : nextIdentityColor(this.world.groups.map((g) => ({ identity: g.appearance })));
    this.world.groups.push({ id, name: trimmed, appearance: { color: picked }, position: this.world.groups.length });
    this.log.add({ at: now, category: 'config', level: 'info', message: `Grupo ${trimmed} creado` });
    this.invalidateGroups();
    return id;
  }

  renameServerGroup(groupId: string, name: string, now: number): void {
    const group = this.group(groupId);
    const trimmed = this.validGroupName(name, groupId);
    if (trimmed === group.name) return;
    this.log.add({ at: now, category: 'config', level: 'info', message: `Grupo ${group.name} renombrado a ${trimmed}` });
    group.name = trimmed;
    this.invalidateGroups();
  }

  setServerGroupAppearance(groupId: string, appearance: AppearanceDto, now: number): void {
    const group = this.group(groupId);
    const next = this.validAppearance(appearance);
    if (sameAppearance(group.appearance, next)) return;
    const previous = group.appearance;
    group.appearance = next;
    const onlyColor = previous.icon?.kind === next.icon?.kind && JSON.stringify(previous.icon) === JSON.stringify(next.icon);
    this.log.add({
      at: now,
      category: 'config',
      level: 'info',
      message: onlyColor ? `Color del grupo ${group.name} cambiado` : `Apariencia del grupo ${group.name} cambiada`,
    });
    this.releaseImage(previous.icon, next.icon);
    this.invalidateGroups(['plans'], ['plan']);
  }

  // =========================================================================
  // Appearance and images (SDD §6.10.1)
  // =========================================================================

  setServerAppearance(serverId: string, appearance: AppearanceDto, now: number): void {
    const server = this.server(serverId);
    const next = this.validAppearance(appearance);
    const previous = server.appearance ?? {};
    if (sameAppearance(previous, next)) return;
    server.appearance = next;
    this.log.add({ at: now, category: 'config', level: 'info', serverId, message: `Apariencia del servidor ${server.name} cambiada` });
    this.releaseImage(previous.icon, next.icon);
    this.invalidated.emit({ keys: [['schematic'], ['servers'], ['plans'], ['plan'], ['serverGroups'], ['activity']] });
  }

  /** Mirrors `UploadImage`: PNG, JPEG, WebP or GIF up to 5 MB, never SVG; deduplicated. */
  uploadImage(bytes: Uint8Array, now: number): UploadedImageDto {
    const format = sniffImage(bytes);
    if (bytes.length > MAX_UPLOAD_BYTES) throw new EngineError('image_too_large');
    if (format === 'svg' || format === 'unknown') throw new EngineError('image_unsupported');
    const key = contentKey(bytes);
    const existing = Object.entries(this.world.images).find(([, img]) => img.key === key);
    if (existing) return { id: existing[0], size: 256, bytes: bytes.length };
    const id = uuidLike(this.options.random);
    this.world.images[id] = { url: dataUrl(bytes, format), key, createdAt: now };
    return { id, size: 256, bytes: bytes.length };
  }

  imageUrl(imageId: string): string {
    return this.world.images[imageId]?.url ?? '';
  }

  /** Resolved identity of a server: own colour → group colour → accent. */
  identityOf(server: MockServer): IdentityDto {
    const own = server.appearance?.color;
    const group = server.groupId ? this.world.groups.find((g) => g.id === server.groupId)?.appearance.color : undefined;
    const color = own ?? group;
    return {
      ...(color ? { color } : {}),
      hue: color ? hueOf(color) : ACCENT_HUE,
      source: own ? 'own' : group ? 'group' : 'accent',
      ...(server.appearance?.icon ? { icon: server.appearance.icon } : {}),
    };
  }

  private groupIdentity(appearance: AppearanceDto): IdentityDto {
    return {
      ...(appearance.color ? { color: appearance.color } : {}),
      hue: appearance.color ? hueOf(appearance.color) : ACCENT_HUE,
      source: appearance.color ? 'own' : 'accent',
      ...(appearance.icon ? { icon: appearance.icon } : {}),
    };
  }

  private validAppearance(appearance: AppearanceDto): AppearanceDto {
    const icon = appearance.icon;
    if (icon?.kind === 'library' && !ICON_LIBRARY.some((i) => i.key === icon.key)) throw new EngineError('invalid_input');
    if (icon?.kind === 'image' && !this.world.images[icon.id]) throw new EngineError('image_not_found');
    if (appearance.color?.kind === 'custom' && (appearance.color.hue < 0 || appearance.color.hue >= 360)) throw new EngineError('invalid_input');
    return {
      ...(appearance.color ? { color: normalizeColor(appearance.color) } : {}),
      ...(icon ? { icon } : {}),
    };
  }

  /** Deletes the previous image when nobody uses it any more. */
  private releaseImage(previous: IconRef | undefined, next: IconRef | undefined): void {
    if (previous?.kind !== 'image' || (next?.kind === 'image' && next.id === previous.id)) return;
    const used =
      this.world.servers.some((s) => s.appearance?.icon?.kind === 'image' && s.appearance.icon.id === previous.id) ||
      this.world.groups.some((g) => g.appearance.icon?.kind === 'image' && g.appearance.icon.id === previous.id);
    if (!used) delete this.world.images[previous.id];
  }

  reorderServerGroups(groupIds: string[], now: number): void {
    const ids = new Set(groupIds);
    if (ids.size !== groupIds.length || groupIds.length !== this.world.groups.length || this.world.groups.some((g) => !ids.has(g.id))) {
      throw new EngineError('invalid_input');
    }
    for (const g of this.world.groups) g.position = groupIds.indexOf(g.id);
    this.world.groups.sort((a, b) => a.position - b.position);
    this.log.add({ at: now, category: 'config', level: 'info', message: 'Orden de los grupos de servidores cambiado' });
    this.invalidateGroups();
  }

  deleteServerGroup(groupId: string, now: number): void {
    const group = this.group(groupId);
    for (const s of this.world.servers) if (s.groupId === groupId) delete s.groupId;
    this.world.groups = this.world.groups.filter((g) => g !== group);
    this.world.groups.forEach((g, i) => {
      g.position = i;
    });
    this.log.add({ at: now, category: 'config', level: 'info', message: `Grupo ${group.name} eliminado; sus servidores pasan a Sin grupo` });
    this.invalidateGroups(['plans']);
  }

  moveServerToGroup(serverId: string, groupId: string | null, now: number): void {
    const server = this.server(serverId);
    const target = groupId ? this.group(groupId) : null;
    if ((target?.id ?? undefined) === server.groupId) return;
    const from = server.groupId ? this.world.groups.find((g) => g.id === server.groupId) : undefined;
    if (target) server.groupId = target.id;
    else delete server.groupId;
    this.log.add({
      at: now,
      category: 'config',
      level: 'info',
      serverId,
      message: target
        ? `Servidor ${server.name} movido al grupo ${target.name}`
        : `Servidor ${server.name} sacado del grupo ${from?.name ?? ''} (sin grupo)`,
    });
    this.invalidateGroups(['plans']);
  }

  runServerGroupNow(groupId: string, now: number): GroupRunResultDto {
    const result: GroupRunResultDto = { queued: 0, alreadyRunning: 0, offline: 0 };
    for (const plan of this.plansOfGroup(groupId)) {
      if (!plan.resource.enabled) continue;
      if (this.activeRunOf(plan.resource.id)) result.alreadyRunning++;
      else if (this.server(plan.resource.serverId).health === 'offline') result.offline++;
      else {
        this.startRun(plan.resource.id, 'manual', now);
        result.queued++;
      }
    }
    return result;
  }

  setServerGroupPlansEnabled(groupId: string, enabled: boolean): void {
    for (const plan of this.plansOfGroup(groupId)) if (plan.resource.enabled !== enabled) this.setPlanEnabled(plan.resource.id, enabled);
    this.invalidateGroups();
  }

  listServerGroups(now: number): ServerGroupDto[] {
    return structuredClone(this.groupSummaries(this.world.plans.map((p) => this.resourceNode(p, now))));
  }

  private groupSummaries(resources: ResourceNodeDto[]): ServerGroupDto[] {
    return this.world.groups.map((g) => {
      const members = new Set(this.world.servers.filter((s) => s.groupId === g.id).map((s) => s.id));
      const tasks = resources.filter((r) => members.has(r.serverId));
      return {
        id: g.id,
        name: g.name,
        identity: this.groupIdentity(g.appearance),
        position: g.position,
        serverCount: members.size,
        planCount: tasks.length,
        enabledPlanCount: tasks.filter((r) => r.enabled).length,
        copyingCount: tasks.filter((r) => r.lineState === 'copying').length,
        state: aggregateState(tasks.map((r) => r.lineState)),
        storedBytes: tasks.reduce((sum, r) => sum + r.storedBytes, 0),
      };
    });
  }

  private plansOfGroup(groupId: string): MockPlan[] {
    this.group(groupId);
    const members = new Set(this.world.servers.filter((s) => s.groupId === groupId).map((s) => s.id));
    return this.world.plans.filter((p) => members.has(p.resource.serverId));
  }

  /** Server ids of the groups of a filter (`UNGROUPED` = without a group); `null` = no filter. */
  private serversOfGroups(groupIds: string[] | undefined): Set<string> | null {
    if (!groupIds || groupIds.length === 0) return null;
    return new Set(
      this.world.servers
        .filter((s) => groupIds.includes(s.groupId ?? UNGROUPED))
        .map((s) => s.id),
    );
  }

  private validGroupName(name: string, selfId?: string): string {
    const trimmed = name.trim();
    if (trimmed.length === 0 || trimmed.length > 40) throw new EngineError('invalid_input');
    const key = trimmed.toLocaleLowerCase();
    if (this.world.groups.some((g) => g.id !== selfId && g.name.toLocaleLowerCase() === key)) throw new EngineError('name_taken');
    return trimmed;
  }

  private group(groupId: string) {
    const group = this.world.groups.find((g) => g.id === groupId);
    if (!group) throw new EngineError('not_found');
    return group;
  }

  private invalidateGroups(...extra: string[][]): void {
    this.invalidated.emit({ keys: [['schematic'], ['servers'], ['serverGroups'], ['activity'], ...extra] });
  }

  /**
   * `TestAccess` — the result and how long the simulated handshake takes. A key (or
   * certificate) never confirmed stops the test before logging in, like the backend (TOFU,
   * SDD §16): no version, `authenticated: false`.
   */
  testAccess(input: TestAccessInputDto): { result: AccessTestResultDto; delayMs: number } {
    const { result, delayMs } = this.testAccessLoggedIn(input);
    if (!result.ok) return { result, delayMs };
    if (result.hostKey && !result.hostKey.trusted) {
      const { hostKey } = result;
      return { result: { ok: true, authenticated: false, hostKey }, delayMs: Math.round(delayMs * 0.6) };
    }
    return { result: { ...result, authenticated: true }, delayMs };
  }

  private testAccessLoggedIn(input: TestAccessInputDto): { result: AccessTestResultDto; delayMs: number } {
    const host = input.host.trim().toLowerCase();
    const a = input.access;
    const random = createRandom(seedOf(`${host}:${a.kind}`));
    const delayMs = Math.round(between(random, 1_100, 1_900));
    const fail = (code: NonNullable<AccessTestResultDto['error']>['code'], message: string, ms = delayMs) => ({
      result: { ok: false, error: { code, message } },
      delayMs: ms,
    });
    const existing = input.serverId ? this.world.servers.find((s) => s.id === input.serverId) : undefined;
    if (!host || host.endsWith('.invalid') || host.startsWith('nohost')) {
      return fail('dns', `No se encuentra el host «${input.host.trim()}». Revisa el nombre o la IP.`);
    }
    if (host === '192.168.4.20' || host.includes('offline') || existing?.health === 'offline') {
      return fail('timeout', `Sin respuesta de ${input.host.trim()} tras 10 s. Comprueba que el servidor está encendido y accesible.`, delayMs + 1_400);
    }
    if (a.kind === 'local') return { result: { ok: true, latencyMs: 0, serverVersion: 'macOS 26 · APFS' }, delayMs: 600 };
    if (a.kind === 'docker') return dockerTest(input, existing, this.world.knownHosts, random, delayMs);
    if (a.kind === 'redis') {
      if (a.password === 'wrong') return fail('auth', 'Redis rechazó la contraseña (WRONGPASS).');
      return {
        result: { ok: true, latencyMs: Math.round(between(random, 2, 9)), serverVersion: `Redis 7.4.1 · ${a.copy === 'ssh' ? 'RDB por SSH' : 'redis-cli 7.4.1'}` },
        delayMs,
      };
    }
    const product = { mysql: 'MySQL', postgres: 'PostgreSQL', ftp: 'FTP', sftp: 'SSH', mongo: 'MongoDB' }[a.kind];
    const tunnelInput = (a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && a.tunnel ? a.tunnel : undefined;
    // The tunnel resolved like the domain does: the server itself or the bastion, its own login
    // or the SFTP one (the form's, or the stored one).
    const storedSftp = existing?.accessConfigs.find((c) => c.kind === 'sftp');
    const sftpLogin =
      input.sftp ?? (storedSftp?.kind === 'sftp' ? { port: storedSftp.port, user: storedSftp.user, auth: storedSftp.auth } : undefined);
    const tunnel = tunnelInput ? resolveTunnel(tunnelInput, input.host, sftpLogin) : null;
    if (tunnelInput && !tunnel) return fail('auth', 'El túnel usa las credenciales SFTP, pero el servidor no tiene acceso SFTP.');
    if (tunnel) {
      const bastion = tunnel.host.toLowerCase();
      if (!bastion || bastion.endsWith('.invalid') || bastion.startsWith('nohost')) {
        return fail('dns', `No se encuentra el host SSH «${tunnel.host}» del túnel.`);
      }
      if (tunnel.user.trim().toLowerCase() === 'wrong' || tunnel.password === 'wrong') {
        return fail('auth', `El servidor SSH rechazó las credenciales de «${tunnel.user}».`);
      }
      if (input.tunnelOnly) {
        const fingerprint = hostKeyOf(bastion);
        const known = this.world.knownHosts[`${bastion}:${tunnel.port}`];
        return {
          result: {
            ok: true,
            latencyMs: Math.round(existing?.latencyMs ?? between(random, 2, 38)) + 4,
            hostKey: { subject: 'tunnel', algorithm: 'ED25519', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
          },
          delayMs: Math.round(delayMs * 0.7),
        };
      }
    }
    if (a.user.trim().toLowerCase() === 'wrong' || ('password' in a && a.password === 'wrong')) {
      return fail('auth', `${product} rechazó las credenciales de «${a.user}».`);
    }
    if (a.kind === 'mysql' && a.port !== 3306 && a.port !== 3307) {
      return fail('refused', `Conexión rechazada en ${input.host.trim()}:${a.port}. ¿Es el puerto de MySQL?`);
    }
    if (a.kind === 'postgres' && a.port !== 5432 && a.port !== 5433) {
      return fail('refused', `Conexión rechazada en ${input.host.trim()}:${a.port}. ¿Es el puerto de PostgreSQL?`);
    }
    const latencyMs = Math.round(existing?.latencyMs ?? between(random, 2, 38));
    if (a.kind === 'mysql' || a.kind === 'postgres') {
      const serverVersion =
        a.kind === 'mysql' ? (existing?.versions.mysql ?? 'MySQL 8.4.3') : 'PostgreSQL 16.4 · pg_dump 18.1';
      if (!tunnel) {
        if (a.tls === 'disabled') return { result: { ok: true, latencyMs, serverVersion }, delayMs };
        // Its TLS certificate (self-signed): pinned on first use (SDD §16).
        const fingerprint = hostKeyOf(`tls:${host}:${a.port}`);
        const known = this.world.knownHosts[`${host}:${a.port}`];
        return {
          result: {
            ok: true,
            latencyMs,
            serverVersion,
            hostKey: { subject: 'certificate', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
          },
          delayMs,
        };
      }
      const bastion = tunnel.host.toLowerCase();
      const fingerprint = hostKeyOf(bastion);
      const known = this.world.knownHosts[`${bastion}:${tunnel.port}`];
      return {
        result: {
          ok: true,
          latencyMs: latencyMs + 9,
          serverVersion,
          hostKey: { subject: 'tunnel', algorithm: 'ED25519', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
        },
        delayMs,
      };
    }
    if (a.kind === 'ftp') {
      const serverVersion = 'vsFTPd 3.0.5';
      if (a.security === 'plain') return { result: { ok: true, latencyMs, serverVersion }, delayMs };
      const fingerprint = hostKeyOf(`tls:${host}`);
      const known = this.world.knownHosts[`${host}:${a.port}`];
      return {
        result: {
          ok: true,
          latencyMs,
          serverVersion,
          hostKey: { subject: 'certificate', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
        },
        delayMs,
      };
    }
    if (a.kind === 'sftp' && a.jump) {
      const bastion = a.jump.host.trim().toLowerCase();
      if (!bastion || bastion.endsWith('.invalid') || bastion.startsWith('nohost')) {
        return fail('dns', `No se encuentra el host SSH «${a.jump.host}» del bastión.`);
      }
      if (a.jump.user.trim().toLowerCase() === 'wrong' || a.jump.password === 'wrong') {
        return fail('auth', `El bastión rechazó las credenciales de «${a.jump.user}».`);
      }
      const fingerprint = hostKeyOf(`bastion:${bastion}`);
      const knownJump = this.world.knownHosts[`${bastion}:${a.jump.port}`];
      if (knownJump !== fingerprint) {
        return {
          result: {
            ok: true,
            authenticated: false,
            hostKey: { subject: 'bastion', algorithm: 'ED25519', fingerprint, trusted: false, changed: knownJump !== undefined },
          },
          delayMs,
        };
      }
    }
    const fingerprint = hostKeyOf(host);
    const known = this.world.knownHosts[`${host}:${a.port}`];
    return {
      result: {
        ok: true,
        latencyMs,
        serverVersion: existing?.versions.sftp ?? 'OpenSSH_9.6p1',
        hostKey: { subject: 'ssh', algorithm: 'ED25519', fingerprint, trusted: known === fingerprint, changed: known !== undefined && known !== fingerprint },
      },
      delayMs,
    };
  }

  trustHostKey(input: TrustHostKeyInputDto, now: number): void {
    const host = input.host.trim().toLowerCase();
    this.world.knownHosts[`${host}:${input.port}`] = input.fingerprint;
    const server = input.serverId
      ? this.world.servers.find((s) => s.id === input.serverId)
      : this.world.servers.find((s) => s.host.toLowerCase() === host);
    if (server) {
      const kind = input.access ?? 'sftp';
      for (const c of server.accessConfigs) {
        if (kind === 'sftp' && c.kind === 'sftp' && input.jump && c.jump) c.jump.hostKey = input.fingerprint;
        else if (kind === 'sftp' && c.kind === 'sftp' && c.port === input.port) c.hostKey = input.fingerprint;
        if (kind === 'ftp' && c.kind === 'ftp') c.certificate = input.fingerprint;
        if ((c.kind === 'mysql' || c.kind === 'postgres' || c.kind === 'mongo') && c.kind === kind) {
          // The tunnel's host key or, reached directly, the TLS certificate of the database.
          if (c.tunnel) c.tunnel.hostKey = input.fingerprint;
          else c.certificate = input.fingerprint;
        }
      }
    }
    this.log.add({
      at: now,
      category: 'config',
      level: 'info',
      ...(server ? { serverId: server.id } : {}),
      message: `Huella SSH de confianza para ${host}:${input.port} (${input.fingerprint.slice(0, 19)}…)`,
    });
    this.invalidated.emit({ keys: [['servers'], ['activity']] });
  }

  // =========================================================================
  // Settings
  // =========================================================================

  /**
   * The login item cannot be read (`?loginItem=blocked`: a managed or sandboxed system). The
   * switch shows the reason and changing it fails.
   */
  loginItemError: string | null = null;

  updateSettings(patch: SettingsPatchDto, now: number): void {
    if (patch.launchAtLogin !== undefined && this.loginItemError) throw new EngineError(this.loginItemError);
    const s = this.world.settings;
    const next: SettingsDto = { ...s, ...patch };
    // The webhook changes only through `SetWebhook`; the verification status is the backend's.
    if (s.notifications && patch.notifications) next.notifications = { ...patch.notifications, webhook: s.notifications.webhook };
    if (s.verification && patch.verification) {
      const { enabled, everyDays, windowStartHour, windowEndHour } = patch.verification;
      if (everyDays < 1 || everyDays > 90 || windowStartHour < 0 || windowStartHour > 23 || windowEndHour < 0 || windowEndHour > 23) throw new EngineError('invalid_input');
      next.verification = { ...s.verification, enabled, everyDays, windowStartHour, windowEndHour };
    }
    if (next.runLogRetentionDays !== undefined && (next.runLogRetentionDays < 1 || next.runLogRetentionDays > 3650)) throw new EngineError('invalid_input');
    if (next.maxConcurrentRuns < 1 || next.maxConcurrentRuns > 16 || next.perServerConcurrency < 1 || next.perServerConcurrency > 8) {
      throw new EngineError('invalid_input');
    }
    if (!next.repositoryPath.trim() || !next.stagingPath.trim()) throw new EngineError('invalid_input');
    const changed = (Object.keys(patch) as (keyof SettingsDto)[]).filter((k) => JSON.stringify(s[k]) !== JSON.stringify(next[k]));
    this.world.settings = next;
    if (patch.repositoryPath && patch.repositoryPath !== s.repositoryPath) this.world.local.repositoryPath = patch.repositoryPath;
    if (changed.length > 0) {
      this.log.add({ at: now, category: 'config', level: 'info', message: `Ajustes cambiados: ${changed.join(', ')}` });
    }
    this.invalidated.emit({ keys: [['settings'], ['activity'], ['schematic'], ['diagnostics']] });
  }

  // =========================================================================
  // Queries
  // =========================================================================

  schematic(now: number): SchematicDto {
    const usedByArka = this.world.plans.reduce((sum, p) => sum + storedBytes(p), 0);
    const local = this.world.local;
    const resources = this.world.plans.map((p) => this.resourceNode(p, now));
    return structuredClone({
      localNode: {
        hostName: local.hostName,
        model: local.model,
        repositoryPath: local.repositoryPath,
        mounted: local.mounted,
        totalBytes: local.totalBytes,
        freeBytes: Math.max(0, local.totalBytes - local.otherBytes - usedByArka),
        usedByArkaBytes: usedByArka,
        versionCount: this.world.plans.reduce((sum, p) => sum + availableVersions(p).length, 0),
        activeRuns: this.runs.size,
      },
      servers: this.world.servers.map((s) => this.serverNode(s)),
      resources,
      groups: this.groupSummaries(resources),
    });
  }

  planDetail(planId: string, now: number): PlanDetailDto {
    const plan = this.plan(planId);
    const server = this.server(plan.resource.serverId);
    const ghosts = plan.versions.filter((v) => v.status === 'deleted').slice(0, DETAIL_GHOSTS);
    const live = plan.versions.filter((v) => v.status !== 'deleted');
    const versions = [...live, ...ghosts].sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1));
    return structuredClone({
      resource: this.resourceNode(plan, now),
      server: this.serverNode(server),
      retentionLabel: describeRetention(plan.retention, i18n.t, i18n.language),
      versions,
      breakdown: plan.breakdown,
    });
  }

  /** `ListDatabases`: the database accesses and what the tasks cover (SDD §14.4). */
  listDatabases(now: number): DatabaseListDto {
    const plans = this.listPlans(now);
    const accesses: DatabaseAccessDto[] = [];
    for (const s of this.world.servers) {
      for (const c of s.accessConfigs) {
        if (c.kind !== 'mysql' && c.kind !== 'postgres' && c.kind !== 'mongo' && c.kind !== 'redis') continue;
        const version = plans.find((p) => p.serverId === s.id && p.source.kind === 'database' && p.source.access === c.kind);
        const resource = version ? this.world.plans.find((p) => p.resource.id === version.id)?.resource : undefined;
        accesses.push({
          serverId: s.id,
          access: c.kind,
          engine: c.kind === 'mongo' ? 'mongodb' : c.kind,
          ...(resource?.engineVersion ? { engineVersion: resource.engineVersion } : {}),
          tunnel: 'tunnel' in c && c.tunnel !== undefined,
        });
      }
    }
    const covered: CoveredDatabaseDto[] = [];
    for (const p of plans) {
      if (p.source.kind !== 'database') continue;
      const src = p.source;
      // Database servers, databases in containers and SQLite files, like `ListDatabases`.
      const engine: DbEngineKind | null = src.container
        ? src.container.engine
        : src.file
          ? 'sqlite'
          : src.access === 'mongo'
            ? 'mongodb'
            : src.access === 'mysql' || src.access === 'postgres' || src.access === 'redis'
              ? src.access
              : null;
      if (!engine) continue;
      const plan: CoveringPlanDto = {
        id: p.id,
        name: p.name,
        lineState: p.lineState,
        enabled: p.enabled,
        ...(p.lastRun ? { lastRun: p.lastRun } : {}),
        ...(p.nextRunAt ? { nextRunAt: p.nextRunAt } : {}),
        ...(p.activeRunId ? { activeRunId: p.activeRunId } : {}),
      };
      const container = src.container?.name;
      const path = src.file?.path;
      const same = covered.find((c) => c.serverId === p.serverId && c.access === src.access && c.database === src.database && c.container === container && c.path === path);
      if (same) {
        same.plans.push(plan);
        continue;
      }
      covered.push({
        serverId: p.serverId,
        access: src.access,
        engine,
        database: src.database,
        ...(container ? { container } : {}),
        ...(path ? { path } : {}),
        ...(p.sizeBytes !== undefined ? { sizeBytes: p.sizeBytes } : {}),
        ...(p.itemCount !== undefined ? { itemCount: p.itemCount } : {}),
        plans: [plan],
      });
    }
    return { accesses, covered };
  }

  listPlans(now: number): PlanDto[] {
    const out = this.world.plans.map((p) => {
      const node = this.resourceNode(p, now);
      const server = this.server(p.resource.serverId);
      const dto: PlanDto = {
        id: p.resource.id,
        name: p.name,
        serverId: server.id,
        serverName: server.name,
        ...(server.groupId ? { groupId: server.groupId } : {}),
        serverIdentity: this.identityOf(server),
        source: p.source,
        schedule: p.schedule,
        retention: p.retention,
        options: p.options,
        enabled: p.resource.enabled,
        createdAt: p.createdAt,
        lineState: node.lineState,
        versionsKept: node.versionsKept,
        storedBytes: node.storedBytes,
        ...(node.activeRunId ? { activeRunId: node.activeRunId } : {}),
        ...(node.lastRun ? { lastRun: node.lastRun } : {}),
        ...(node.nextRunAt ? { nextRunAt: node.nextRunAt } : {}),
        ...(node.sizeBytes !== undefined ? { sizeBytes: node.sizeBytes } : {}),
        ...(node.itemCount !== undefined ? { itemCount: node.itemCount } : {}),
        ...(node.versionsMax !== undefined ? { versionsMax: node.versionsMax } : {}),
      };
      return dto;
    });
    return structuredClone(out.sort((a, b) => a.serverName.localeCompare(b.serverName) || a.name.localeCompare(b.name)));
  }

  listServers(): ServerDto[] {
    return structuredClone(this.world.servers.map((s) => this.serverDto(s)));
  }

  getServer(serverId: string): ServerDto {
    return structuredClone(this.serverDto(this.server(serverId)));
  }

  listVersions(filter: VersionFilterDto, req: PageRequestDto): PageDto<VersionDto> {
    const all = [...this.world.plans, ...this.world.deletedPlans].flatMap((p) => p.versions);
    const groups = this.serversOfGroups(filter.groupIds);
    const items = all.filter((v) => matchesVersion(v, filter) && (!groups || groups.has(v.serverId))).sort((a, b) => (a.createdAt < b.createdAt ? 1 : a.createdAt > b.createdAt ? -1 : 0));
    return structuredClone(page(items, req));
  }

  listActivity(filter: ActivityFilterDto, cursor: ActivityCursorDto | null, limit: number): ActivityPageDto {
    const out: ActivityDto[] = [];
    const list = this.world.activity;
    const groups = this.serversOfGroups(filter.groupIds);
    for (let i = list.length - 1; i >= 0; i--) {
      const a = list[i];
      if (a && matchesActivity(a, filter) && (!groups || (a.serverId !== undefined && groups.has(a.serverId)))) out.push(a);
    }
    out.sort((a, b) => (a.ts < b.ts ? 1 : a.ts > b.ts ? -1 : b.id - a.id));
    const after = cursor ? out.filter((a) => a.ts < cursor.ts || (a.ts === cursor.ts && a.id < cursor.id)) : out;
    const items = after.slice(0, Math.max(0, limit));
    const last = items.at(-1);
    const hasMore = after.length > items.length;
    return structuredClone({
      items,
      hasMore,
      ...(hasMore && last ? { nextCursor: { ts: last.ts, id: last.id } } : {}),
    });
  }

  listRunOutcomes(filter: RunOutcomeFilterDto): RunOutcomeDto[] {
    const from = Date.parse(filter.from);
    const out: RunOutcomeDto[] = [];
    for (const r of this.world.runs) {
      if (r.endedAt === undefined || r.endedAt < from) continue;
      if (filter.serverIds?.length && !filter.serverIds.includes(r.serverId)) continue;
      if (filter.planIds?.length && !filter.planIds.includes(r.planId)) continue;
      const outcome = r.state === 'succeeded' ? (r.warnings > 0 ? 'warnings' : 'succeeded') : r.state === 'failed' ? 'failed' : r.state === 'cancelled' ? 'cancelled' : null;
      if (!outcome) continue;
      out.push({
        runId: r.runId,
        planId: r.planId,
        serverId: r.serverId,
        startedAt: iso(r.startedAt),
        endedAt: iso(r.endedAt),
        durationMs: Math.max(0, r.endedAt - r.startedAt),
        outcome,
        ...(r.error !== undefined ? { error: r.error } : {}),
      });
    }
    return out;
  }

  runDetail(runId: string, now: number): RunDetailDto {
    const run = this.world.runs.find((r) => r.runId === runId);
    if (!run) throw new EngineError('run_not_found');
    const plan = this.anyPlan(run.planId);
    const server = this.world.servers.find((s) => s.id === run.serverId);
    const active = this.runs.get(runId);
    const phases = structuredClone(run.phases);
    const current = phases.at(-1);
    if (active && current && current.outcome === 'running') current.durationMs = Math.max(0, now - Date.parse(current.startedAt));
    const end = run.endedAt ?? now;
    return {
      runId,
      planId: run.planId,
      planName: plan?.name ?? run.planId,
      serverId: run.serverId,
      serverName: server?.name ?? '',
      kind: plan?.resource.kind ?? 'database',
      trigger: run.trigger,
      state: run.state,
      attempt: run.attempt,
      startedAt: iso(run.startedAt),
      ...(run.endedAt !== undefined ? { endedAt: iso(run.endedAt) } : {}),
      durationMs: Math.round(end - run.startedAt),
      phases,
      ...(run.versionId ? { versionId: run.versionId } : {}),
      ...(run.error ? { error: run.error } : {}),
      logPath: `~/Library/Logs/Arka/runs/${runId}.log`,
      log: plan ? runLog(run, plan, server, phases, this.world.settings) : [],
    };
  }

  browse(req: BrowseRequestDto): BrowseResultDto {
    const server = this.server(req.serverId);
    if (server.health === 'offline') throw new EngineError('server_offline');
    // The tables of a SQLite file (ADR-007).
    if (req.sqliteFile !== undefined) {
      const tables = listSqliteTables(server.id, req.sqliteFile);
      if (!tables) throw new EngineError('not_found');
      return { kind: 'tables', database: req.sqliteFile.split('/').pop() ?? req.sqliteFile, tables: structuredClone(tables) };
    }
    if (req.access === 'mongo' || req.access === 'redis') {
      if (!req.path) return { kind: 'databases', databases: mockNewSourceDatabases(req.access) };
      const tables = mockNewSourceTables(req.access, req.path);
      if (!tables) throw new EngineError('not_found');
      return { kind: 'tables', database: req.path, tables };
    }
    if (req.access === 'mysql' || req.access === 'postgres') {
      if (!req.path) return { kind: 'databases', databases: listDatabases(server.id) };
      const tables = listTables(server.id, req.path);
      if (!tables) throw new EngineError('not_found');
      return { kind: 'tables', database: req.path, tables: structuredClone(tables) };
    }
    return listDirectory(server.id, req.path ?? '/');
  }

  previewFileSelection(req: FileSelectionRequestDto): FileSelectionPreviewDto {
    const server = this.server(req.serverId);
    return previewFiles(server.id, req.root, req.include, req.exclude, {
      ...(req.respectArkaignore !== undefined ? { respectArkaignore: req.respectArkaignore } : {}),
      ...(req.respectGitignore !== undefined ? { respectGitignore: req.respectGitignore } : {}),
    });
  }

  previewSchedule(schedule: ScheduleDto, now: number, count = 5): string[] {
    if (validateSchedule(schedule, now) !== null) return [];
    return firesBetween(schedule, now + 1, now + 400 * DAY, count, now).map(iso);
  }

  previewRetention(req: RetentionPreviewRequestDto, now: number): RetentionPreviewDto {
    const plan = req.planId ? this.world.plans.find((p) => p.resource.id === req.planId) : undefined;
    const lastStored = plan ? availableVersions(plan)[0]?.storedSize : undefined;
    const out = simulateRetentionPreview({
      policy: req.policy,
      schedule: req.schedule,
      now,
      days: req.days,
      versionBytes: req.versionBytes ?? lastStored,
      anchor: plan?.anchor,
    });
    if (plan) {
      const available = availableVersions(plan);
      const ev = evaluateRetention(
        req.policy,
        available.map((v) => ({ id: v.id, at: Date.parse(v.createdAt), bytes: v.storedSize, pinned: v.pinned })),
        now,
      );
      out.current = {
        deleteCount: ev.deleted.size,
        freedBytes: available.filter((v) => ev.deleted.has(v.id)).reduce((s, v) => s + v.storedSize, 0),
        keepCount: ev.kept.size,
      };
    }
    return out;
  }

  settings(): SettingsDto {
    const out = structuredClone(this.world.settings);
    if (this.loginItemError) return { ...out, launchAtLogin: false, launchAtLoginError: this.loginItemError };
    return out;
  }

  diagnostics(now: number): DiagnosticsDto {
    return {
      appVersion: '0.1.0',
      build: 'mock',
      os: 'macOS 26.1 (arm64)',
      dataDir: '~/Library/Application Support/Arka',
      databasePath: '~/Library/Application Support/Arka/arka.db',
      logsDir: '~/Library/Logs/Arka',
      schedulerRunning: true,
      repositoryMounted: this.world.local.mounted,
      keychainAvailable: true,
      pendingOutbox: 0,
      activeRuns: this.runs.size,
      uptimeS: Math.round((now - this.world.bootedAt) / 1000),
    };
  }

  activeProgress(): RunProgressDto[] {
    return [...this.runs.values()].map((run) => this.toProgress(run));
  }

  // =========================================================================
  // Simulation
  // =========================================================================

  tick(now: number): void {
    const dt = Math.max(0, Math.min(1_000, now - this.lastTick));
    this.lastTick = now;

    for (const run of [...this.runs.values()]) this.advance(run, dt, now);

    this.autoLaunch(now);
    this.jitterHealth(now);
    this.runProbes(now);

    if (this.runs.size > 0) this.progress.emit(this.activeProgress());
  }

  private advance(run: ActiveRun, dt: number, now: number): void {
    if (run.cancelRequestedAt !== null) {
      if (now - run.cancelRequestedAt >= CANCEL_DELAY_MS) this.finish(run, 'cancelled', now);
      return;
    }
    const plan = this.plan(run.planId);
    const r = this.options.random;
    const factor = DATA_FACTOR[run.phase];
    const t = (now - run.startedAt) / 1000;
    const variability = 1 + 0.22 * Math.sin(t / 1.9 + run.wobble) + 0.1 * Math.sin(t / 0.7) + (r() - 0.5) * 0.12;
    const target = factor ? plan.throughputBps * factor * variability : 0;
    // Smooth the sample so MB/s does not jitter like noise.
    run.throughputBps = run.throughputBps + (target - run.throughputBps) * 0.35;
    // Walking a files source is the slow part of Preparing (many folders over the internet).
    const speed = factor ? Math.max(0.4, variability) : run.phase === 'preparing' && plan.source.kind === 'files' ? PREPARING_SLOWDOWN : 1;
    run.fraction = Math.min(1, run.fraction + (dt / run.durationMs) * speed);

    if (run.failAt !== null && run.fraction >= run.failAt) {
      this.finish(run, 'failed', now);
      return;
    }
    const phase = phaseAt(run.fraction);
    if (phase !== run.phase) {
      this.closePhase(run, now, 'succeeded');
      run.phase = phase;
      run.phaseStartedAt = now;
      run.record.phases.push({ phase, startedAt: iso(now), durationMs: 0, outcome: 'running' });
      this.emitState(run, 'running');
    }
    if (run.fraction >= 1) this.finish(run, 'succeeded', now);
  }

  private closePhase(run: ActiveRun, now: number, outcome: 'succeeded' | 'failed' | 'cancelled'): void {
    const current = run.record.phases.at(-1);
    if (current && current.outcome === 'running') {
      current.durationMs = Math.max(1, Math.round(now - Date.parse(current.startedAt)));
      current.outcome = outcome;
    }
  }

  private finish(run: ActiveRun, outcome: 'succeeded' | 'failed' | 'cancelled', now: number): void {
    this.runs.delete(run.runId);
    const plan = this.plan(run.planId);
    const durationMs = Math.round(now - run.startedAt);
    this.closePhase(run, now, outcome);
    run.record.state = outcome;
    run.record.endedAt = now;
    if (outcome === 'succeeded') {
      const server = this.server(plan.resource.serverId);
      const version = makeVersion({
        random: this.options.random,
        plan,
        serverName: server.name,
        repositoryPath: this.world.local.repositoryPath,
        at: now,
        durationMs,
        trigger: run.trigger,
        sizeJitter: 0.01,
      });
      plan.versions.unshift(version);
      run.record.versionId = version.id;
      this.log.add({ at: now, category: 'run', level: 'info', serverId: plan.resource.serverId, planId: plan.resource.id, runId: run.runId, versionId: version.id, message: runSucceededMessage(plan, version) });
      plan.quotaExceeded = applyRetention(plan, now, this.log);
      plan.resource.lastRun = { at: iso(now), outcome: 'succeeded', durationMs };
      this.notify('runSucceeded', { level: 'info', title: `Copia de ${plan.name} terminada`, body: runSucceededMessage(plan, version), target: { kind: 'run', runId: run.runId } });
      const next = nextRunAt(plan, now);
      if (next) plan.resource.nextRunAt = next;
    } else if (outcome === 'failed') {
      const error = failureMessage(plan, run.phase);
      run.record.error = error;
      plan.resource.lastRun = { at: iso(now), outcome: 'failed', durationMs, error };
      this.log.add({ at: now, category: 'run', level: 'error', serverId: plan.resource.serverId, planId: plan.resource.id, runId: run.runId, message: runFailedMessage(plan, run.phase, error) });
      this.notify('runFailed', { level: 'error', title: `Ha fallado la copia de ${plan.name}`, body: error, target: { kind: 'run', runId: run.runId } });
    } else {
      this.log.add({ at: now, category: 'run', level: 'warn', serverId: plan.resource.serverId, planId: plan.resource.id, runId: run.runId, message: `Copia de ${plan.name} cancelada durante ${PHASE_ES[run.phase]}` });
    }
    const next = plan.resource.nextRunAt ? Date.parse(plan.resource.nextRunAt) : Infinity;
    if (next <= now && plan.resource.enabled) {
      const n = nextRunAt(plan, now);
      plan.resource.nextRunAt = n ?? new Date(now + plan.intervalMs).toISOString();
    }
    this.emitState(run, outcome);
    this.invalidate(run.planId, ['activity'], ['versions'], ['runOutcomes'], ['run', run.runId]);
    if (outcome === 'succeeded') this.emitRepository();
  }

  /**
   * `PauseSchedule` (SDD §14.15): no scheduled copy starts while it holds; the due ones start
   * when it ends (`RunOnce`). "Copiar ahora" is not affected.
   */
  schedulePause: { since: number; until?: number } | null = null;

  pauseSchedule(until: string | null, now: number): void {
    const end = until === null ? undefined : Date.parse(until);
    if (end !== undefined && (Number.isNaN(end) || end <= now)) throw new EngineError('invalid_input');
    const since = this.schedulePause && this.pauseHolds(now) ? this.schedulePause.since : now;
    this.schedulePause = end === undefined ? { since } : { since, until: end };
    this.log.add({ at: now, category: 'system', level: 'info', message: end === undefined ? 'Copias programadas en pausa hasta que se reanuden' : `Copias programadas en pausa durante ${pauseSpan(end - now)}` });
    this.invalidated.emit({ keys: [['tray'], ['activity']] });
  }

  resumeSchedule(now: number, expired = false): boolean {
    if (!this.schedulePause) return false;
    this.schedulePause = null;
    this.log.add({ at: now, category: 'system', level: 'info', message: expired ? 'Copias programadas reanudadas: terminó la pausa' : 'Copias programadas reanudadas' });
    this.invalidated.emit({ keys: [['tray'], ['activity']] });
    return true;
  }

  private pauseHolds(now: number): boolean {
    const p = this.schedulePause;
    return p !== null && (p.until === undefined || now < p.until);
  }

  private autoLaunch(now: number): void {
    if (this.schedulePause) {
      if (this.pauseHolds(now)) return;
      this.resumeSchedule(now, true);
    }
    const { maxConcurrent, saturate, autoEveryMs } = this.options;
    // Plans whose schedule is due run on their own.
    for (const plan of this.world.plans) {
      const next = plan.resource.nextRunAt ? Date.parse(plan.resource.nextRunAt) : Infinity;
      if (next <= now && this.eligible(plan)) {
        if (this.runs.size < maxConcurrent) this.startRun(plan.resource.id, 'scheduled', now);
        else plan.resource.nextRunAt = new Date(now + 60_000).toISOString();
      }
    }
    if (autoEveryMs <= 0) return;
    const wantsMore = saturate ? this.runs.size < maxConcurrent : now >= this.nextAutoAt && this.runs.size < maxConcurrent;
    if (!wantsMore) return;
    const candidates = this.world.plans.filter((p) => this.eligible(p));
    if (candidates.length > 0) {
      const plan = candidates[Math.floor(this.options.random() * candidates.length)];
      if (plan) this.startRun(plan.resource.id, 'scheduled', now);
    }
    this.nextAutoAt = now + autoEveryMs * between(this.options.random, 0.7, 1.3);
  }

  private jitterHealth(now: number): void {
    if (now < this.nextHealthAt) return;
    this.nextHealthAt = now + 3_000;
    const online = this.world.servers.filter((s) => s.health === 'online' && s.latencyMs !== undefined);
    const server = online[Math.floor(this.options.random() * online.length)];
    if (!server || server.latencyMs === undefined) return;
    const base = server.latencyMs;
    server.latencyMs = Math.max(1, Math.round(base + (this.options.random() - 0.5) * Math.max(2, base * 0.4)));
    server.lastCheckedAt = iso(now);
    this.health.emit({ serverId: server.id, health: server.health, latencyMs: server.latencyMs });
  }

  /** First health probe of a freshly registered (or re-hosted) server. */
  private runProbes(now: number): void {
    for (const [serverId, at] of this.probes) {
      if (now < at) continue;
      this.probes.delete(serverId);
      const server = this.world.servers.find((s) => s.id === serverId);
      if (!server) continue;
      const host = server.host.toLowerCase();
      const down = host.includes('offline') || host.endsWith('.invalid');
      server.health = down ? 'offline' : 'online';
      server.lastCheckedAt = iso(now);
      if (down) {
        server.offlineSince = iso(now);
        delete server.latencyMs;
      } else {
        server.latencyMs = Math.round(between(createRandom(seedOf(host)), 2, 30));
        delete server.offlineSince;
      }
      this.log.add({
        at: now,
        category: 'health',
        level: down ? 'error' : 'info',
        serverId,
        message: down ? `${server.name} sin conexión (timeout 10 s)` : `${server.name} en línea (${server.latencyMs ?? 0} ms)`,
      });
      this.health.emit({ serverId, health: server.health, ...(server.latencyMs !== undefined ? { latencyMs: server.latencyMs } : {}), ...(server.offlineSince ? { offlineSince: server.offlineSince } : {}) });
      this.invalidated.emit({ keys: [['schematic'], ['servers'], ['activity']] });
    }
  }

  private eligible(plan: MockPlan): boolean {
    const server = this.server(plan.resource.serverId);
    return plan.resource.enabled && server.health !== 'offline' && !this.activeRunOf(plan.resource.id);
  }

  /** Preparing: its step and, for a files source, what the walk has found so far. */
  private preparingProgress(run: ActiveRun, plan: MockPlan): Partial<RunProgressDto> {
    const share = Math.min(1, run.fraction / PREPARING_SHARE);
    const source = plan.source;
    const files = source.kind === 'files';
    if (share < 0.08) return { step: 'connecting', itemsDone: 0 };
    if (share < 0.88) {
      if (source.kind !== 'files') return { step: 'estimatingDatabase', itemsDone: 0 };
      const walked = (share - 0.08) / 0.8;
      const found = Math.floor((plan.resource.itemCount ?? 0) * walked);
      const sample = plan.itemSamples[Math.floor(walked * 97) % Math.max(1, plan.itemSamples.length)] ?? '';
      const root = source.root.replace(/\/$/, '');
      const rel = sample.startsWith(root) ? sample.slice(root.length + 1) : sample;
      const dir = rel.includes('/') ? rel.slice(0, rel.lastIndexOf('/')) : '';
      return {
        step: 'listing',
        itemsDone: found,
        foundBytes: Math.round((plan.resource.sizeBytes ?? 0) * walked),
        foundDirs: Math.max(1, Math.round(found / 14)),
        currentItem: dir ? `${root}/${dir}` : root,
      };
    }
    return files
      ? { step: 'checkingDestination', itemsDone: plan.resource.itemCount ?? 0, foundBytes: plan.resource.sizeBytes ?? 0 }
      : { step: 'checkingDestination', itemsDone: 0 };
  }

  private toProgress(run: ActiveRun): RunProgressDto {
    const plan = this.plan(run.planId);
    if (run.phase === 'preparing') {
      return {
        runId: run.runId,
        planId: run.planId,
        serverId: run.serverId,
        phase: run.phase,
        bytesDone: 0,
        throughputBps: 0,
        itemsDone: 0,
        ...this.preparingProgress(run, plan),
      };
    }
    const size = plan.resource.sizeBytes ?? 0;
    const items = plan.resource.itemCount;
    const extractShare = Math.min(1, Math.max(0, (run.fraction - 0.05) / 0.47));
    const itemsDone = items ? Math.floor(items * extractShare) : 0;
    const sample = plan.itemSamples[itemsDone % Math.max(1, plan.itemSamples.length)];
    const remainingMs = (1 - run.fraction) * run.durationMs;
    return {
      runId: run.runId,
      planId: run.planId,
      serverId: run.serverId,
      phase: run.phase,
      bytesDone: Math.round(size * run.fraction),
      bytesTotal: size,
      itemsDone,
      ...(items !== undefined ? { itemsTotal: items } : {}),
      throughputBps: Math.max(0, Math.round(run.throughputBps)),
      etaS: Math.max(0, Math.round(remainingMs / 1000)),
      ...(sample && run.phase === 'extracting' ? { currentItem: sample } : {}),
    };
  }

  // =========================================================================
  // Helpers
  // =========================================================================

  private resourceNode(p: MockPlan, now: number): ResourceNodeDto {
    const run = this.activeRunOf(p.resource.id);
    const server = this.server(p.resource.serverId);
    const cap = retentionCap(p.retention);
    return structuredClone({
      ...p.resource,
      scheduleLabel: describeSchedule(p.schedule, i18n.t, i18n.language),
      ...(cap !== undefined ? { versionsMax: cap } : {}),
      versionsKept: availableVersions(p).length,
      storedBytes: storedBytes(p),
      damagedVersions: p.versions.filter((v) => v.status === 'corrupt' || v.status === 'missing').length,
      lineState: this.restoringPlans().has(p.resource.id) ? 'restoring' : deriveLineState(p, server, run !== undefined, now),
      ...(run ? { activeRunId: run.runId } : {}),
      identity: this.identityOf(server),
      ...(p.options.format === 'dedup' && p.resource.kind === 'files' ? { format: 'dedup' as const } : {}),
      ...(() => {
        const transit = transitOf(server.accessConfigs.find((c) => c.kind === p.resource.access));
        return transit ? { transit } : {};
      })(),
    });
  }

  private serverNode(s: MockServer): ServerNodeDto {
    return {
      id: s.id,
      name: s.name,
      host: s.host,
      health: s.health,
      ...(s.latencyMs !== undefined ? { latencyMs: s.latencyMs } : {}),
      ...(s.offlineSince ? { offlineSince: s.offlineSince } : {}),
      accesses: s.accessConfigs.map((a) => a.kind),
      ...(s.groupId ? { groupId: s.groupId } : {}),
      identity: this.identityOf(s),
    };
  }

  private serverDto(s: MockServer): ServerDto {
    return {
      ...this.serverNode(s),
      accessConfigs: structuredClone(s.accessConfigs),
      planIds: this.world.plans.filter((p) => p.resource.serverId === s.id).map((p) => p.resource.id),
      ...(s.lastCheckedAt ? { lastCheckedAt: s.lastCheckedAt } : {}),
    };
  }

  /** The stored access, with the reference to the login it borrows (SDD §6.2): no secret of its own. */
  private toConfig(host: string, a: AccessInputDto, previous: AccessConfigDto | undefined, sftp?: AccessInputDto): AccessConfigDto {
    const config = this.toOwnConfig(host, a, previous, sftp);
    const loginFrom = 'loginFrom' in a ? a.loginFrom : undefined;
    if (!loginFrom) return config;
    switch (config.kind) {
      case 'mysql':
      case 'postgres':
      case 'mongo':
      case 'ftp':
      case 'redis':
        return { ...config, loginFrom, hasSecret: false };
      default:
        return config;
    }
  }

  private toOwnConfig(host: string, a: AccessInputDto, previous: AccessConfigDto | undefined, sftp?: AccessInputDto): AccessConfigDto {
    if (a.kind === 'local') return a.folder ? { kind: 'local', folder: structuredClone(a.folder) } : { kind: 'local' };
    const prevSecret = previous && previous.kind !== 'local' ? previous.hasSecret : false;
    if (a.kind === 'docker') return dockerConfig(host, a, previous, this.world.knownHosts);
    // MongoDB (a database with its authentication database) and Redis.
    if (a.kind === 'redis') {
      return {
        kind: 'redis',
        port: a.port,
        ...(a.user?.trim() ? { user: a.user.trim() } : {}),
        hasSecret: a.password === undefined ? prevSecret : a.password !== '',
        copy: a.copy,
      };
    }
    if (a.kind === 'mongo') {
      return {
        kind: 'mongo',
        port: a.port,
        user: a.user.trim(),
        tls: a.tls,
        hasSecret: a.password ? true : prevSecret,
        authSource: a.authSource?.trim() || 'admin',
      };
    }
    if (a.kind === 'mysql' || a.kind === 'postgres') {
      const t = a.tunnel;
      const sftpConfig = sftp?.kind === 'sftp' ? sftp : undefined;
      const r = t ? resolveTunnel(t, host, sftpConfig) : null;
      const tunnelKey = r ? this.world.knownHosts[`${r.host.toLowerCase()}:${r.port}`] : undefined;
      const base = { port: a.port, user: a.user.trim(), tls: a.tls, hasSecret: a.password ? true : prevSecret };
      const tunnel =
        t && r
          ? {
              via: t.via,
              credentials: t.credentials,
              host: r.host,
              port: r.port,
              user: r.user,
              auth: r.auth,
              ...(r.privateKeyPath ? { privateKeyPath: r.privateKeyPath } : {}),
              ...(tunnelKey ? { hostKey: tunnelKey } : {}),
              dbHost: r.dbHost,
            }
          : undefined;
      return a.kind === 'mysql' ? { kind: 'mysql', ...base, ...(tunnel ? { tunnel } : {}) } : { kind: 'postgres', ...base, ...(tunnel ? { tunnel } : {}) };
    }
    if (a.kind === 'ftp') {
      const cert = a.security === 'plain' ? undefined : this.world.knownHosts[`${host.toLowerCase()}:${a.port}`];
      return {
        kind: 'ftp',
        port: a.port,
        user: a.user.trim(),
        security: a.security,
        hasSecret: a.password ? true : prevSecret,
        ...(cert ? { certificate: cert } : {}),
      };
    }
    const known = this.world.knownHosts[`${host.toLowerCase()}:${a.port}`];
    const jump = a.jump
      ? {
          host: a.jump.host.trim(),
          port: a.jump.port,
          user: a.jump.user.trim(),
          auth: a.jump.auth,
          ...(a.jump.auth === 'key' ? { privateKeyPath: a.jump.privateKeyPath } : {}),
          ...(this.world.knownHosts[`${a.jump.host.trim().toLowerCase()}:${a.jump.port}`]
            ? { hostKey: this.world.knownHosts[`${a.jump.host.trim().toLowerCase()}:${a.jump.port}`] }
            : {}),
        }
      : undefined;
    return {
      kind: 'sftp',
      port: a.port,
      user: a.user.trim(),
      auth: a.auth,
      ...(a.auth === 'key' ? { privateKeyPath: a.privateKeyPath } : {}),
      hasSecret: a.auth === 'password' ? (a.password ? true : prevSecret) : Boolean(a.passphrase),
      ...(known ? { hostKey: known } : {}),
      ...(jump ? { jump } : {}),
    };
  }

  private validateServer(input: ServerInputDto, selfId?: string): void {
    const name = input.name.trim();
    if (!name || !input.host.trim() || input.accesses.length === 0) throw new EngineError('invalid_input');
    if (this.world.servers.some((s) => s.id !== selfId && s.name.toLowerCase() === name.toLowerCase())) throw new EngineError('name_taken');
    const kinds = input.accesses.map((a) => a.kind);
    if (new Set(kinds).size !== kinds.length) throw new EngineError('invalid_input');
    for (const a of input.accesses) {
      if (a.kind === 'local') continue;
      if (a.kind === 'docker') {
        if (!validDockerInput(a, kinds)) throw new EngineError('invalid_input');
        continue;
      }
      if (a.kind === 'redis') {
        if (a.port < 1 || a.port > 65535 || (a.copy === 'ssh' && !kinds.includes('sftp'))) throw new EngineError('invalid_input');
        continue;
      }
      if (!a.user.trim() || a.port < 1 || a.port > 65535) throw new EngineError('invalid_input');
      if (a.kind === 'sftp' && a.auth === 'key' && !a.privateKeyPath.trim()) throw new EngineError('invalid_input');
      if (a.kind === 'mysql' || a.kind === 'postgres') {
        const t = a.tunnel;
        if (t && t.via === 'bastion' && !t.host?.trim()) throw new EngineError('invalid_input');
        if (t && t.credentials === 'own' && !t.user.trim()) throw new EngineError('invalid_input');
        // The SFTP login needs the SFTP access, through the server itself (SDD §6.2).
        if (t && t.credentials === 'sftp' && (t.via !== 'server' || !kinds.includes('sftp'))) throw new EngineError('invalid_input');
      }
    }
  }

  private validatePlan(input: PlanInputDto, now: number, server: MockServer, selfId?: string): void {
    if (!input.name.trim()) throw new EngineError('invalid_input');
    if (this.nameTaken(server.id, input.name.trim(), selfId)) throw new EngineError('name_taken');
    if (validateSchedule(input.schedule, now) !== null) throw new EngineError('invalid_schedule');
    if (validateRetention(input.retention).length > 0) throw new EngineError('invalid_retention');
    if (input.source.kind === 'database' && !input.source.selection.all && input.source.selection.tables.length === 0) {
      throw new EngineError('invalid_input');
    }
    // A database always goes in a zip (`FormatNotSupportedBySource`, ADR-013).
    if (input.options.format === 'dedup' && input.source.kind !== 'files') throw new EngineError('invalid_input');
  }

  private nameTaken(serverId: string, name: string, selfId?: string): boolean {
    return this.world.plans.some((p) => p.resource.serverId === serverId && p.resource.id !== selfId && p.name.toLowerCase() === name.toLowerCase());
  }

  private deriveSource(server: MockServer, source: PlanInputDto['source'], options: PlanInputDto['options']) {
    const common = { throughputBps: 40e6 * (1 + (6 - options.compressionLevel) * 0.05), ratio: ratioFor(source.kind, options), failRate: 0.04 };
    if (source.kind === 'database') {
      const tables = (source.file ? listSqliteTables(server.id, source.file.path) : listTables(server.id, source.database)) ?? [];
      const selected = source.selection.all ? tables : tables.filter((t) => source.selection.tables.includes(t.name));
      const structureOnly = new Set(source.selection.structureOnly);
      const sizeBytes = selected.reduce((s, t) => s + (structureOnly.has(t.name) ? Math.min(t.sizeBytes, 32_768) : t.sizeBytes), 0);
      const rows = selected.reduce((s, t) => s + (structureOnly.has(t.name) ? 0 : (t.rows ?? 0)), 0);
      const top = selected.slice(0, 7).map((t) => ({ label: t.name, bytes: t.sizeBytes, items: t.rows }));
      const rest = selected.slice(7);
      const version = server.versions.mysql ?? 'MySQL 8.4';
      const m = /([\d]+\.[\d]+)/.exec(version);
      return {
        ...common,
        engineVersion: source.file ? 'SQLite 3.46' : version.startsWith('MariaDB') ? `MariaDB ${m?.[1] ?? ''}`.trim() : (m?.[1] ?? '8.4'),
        sizeBytes: Math.max(1e6, sizeBytes),
        itemCount: selected.length,
        breakdown: rest.length > 0 ? [...top, { label: `${rest.length} más`, bytes: rest.reduce((s, t) => s + t.sizeBytes, 0) }] : top,
        contentsLabel: `${formatNumber(selected.length, 'es')} tablas · ${compactRows(rows)} filas`,
        itemSamples: selected.slice(0, 6).map((t) => t.name),
      };
    }
    const preview = previewFiles(server.id, source.root, source.include, source.exclude, {
      ...(source.respectArkaignore !== undefined ? { respectArkaignore: source.respectArkaignore } : {}),
      ...(source.respectGitignore !== undefined ? { respectGitignore: source.respectGitignore } : {}),
    });
    return {
      ...common,
      sizeBytes: Math.max(1e6, preview.bytes),
      itemCount: preview.files,
      breakdown: filesBreakdown(server.id, source.root, source.include, source.exclude),
      contentsLabel: `${formatNumber(preview.files, 'es')} ficheros`,
      itemSamples: preview.sample.map((s) => `${source.root.replace(/\/$/, '')}/${s}`),
    };
  }

  private audit(plan: MockPlan, message: string, at = this.lastTick): void {
    this.log.add({ at, category: 'config', level: 'info', serverId: plan.resource.serverId, planId: plan.resource.id, message });
  }

  private auditRetention(plan: MockPlan, before: RetentionPolicyDto, at: number): void {
    const t = i18n.getFixedT('es');
    this.audit(plan, `Retención de ${plan.name} cambiada: ${describeRetention(before, t, 'es')} → ${describeRetention(plan.retention, t, 'es')}`, at);
  }

  private emitState(run: ActiveRun, state: RunStateEvent['state']): void {
    this.runState.emit({ runId: run.runId, planId: run.planId, serverId: run.serverId, state, phase: run.phase });
  }

  private invalidate(planId: string, ...extra: string[][]): void {
    this.invalidated.emit({ keys: [['schematic'], ['plan', planId], ['plans'], ...extra] });
  }

  private emitRepository(): void {
    const used = this.world.plans.reduce((sum, p) => sum + storedBytes(p), 0);
    const local = this.world.local;
    this.repository.emit({
      mounted: local.mounted,
      usedByArkaBytes: used,
      freeBytes: Math.max(0, local.totalBytes - local.otherBytes - used),
    });
  }

  private activeRunOf(planId: string): ActiveRun | undefined {
    for (const run of this.runs.values()) if (run.planId === planId) return run;
    return undefined;
  }

  private plan(planId: string): MockPlan {
    const plan = this.world.plans.find((p) => p.resource.id === planId);
    if (!plan) throw new EngineError('plan_not_found');
    return plan;
  }

  private anyPlan(planId: string): MockPlan | undefined {
    return this.world.plans.find((p) => p.resource.id === planId) ?? this.world.deletedPlans.find((p) => p.resource.id === planId);
  }

  private version(versionId: string): { plan: MockPlan; version: VersionDto } {
    for (const plan of [...this.world.plans, ...this.world.deletedPlans]) {
      const version = plan.versions.find((x) => x.id === versionId);
      if (version) return { plan, version };
    }
    throw new EngineError('version_not_found');
  }

  private server(serverId: string): MockServer {
    const server = this.world.servers.find((s) => s.id === serverId);
    if (!server) throw new EngineError('server_not_found');
    return server;
  }
}

function ratioFor(kind: 'database' | 'files', options: PlanInputDto['options']): number {
  const level = Math.min(9, Math.max(0, options.compressionLevel));
  const zstd = options.method === 'zstd' ? 0.9 : 1;
  return kind === 'database' ? (0.11 + (9 - level) * 0.014) * zstd : Math.min(0.98, (0.55 + (9 - level) * 0.03) * zstd);
}

function compactRows(rows: number): string {
  if (rows >= 1e6) return `${formatNumber(rows / 1e6, 'es', 1)} M`;
  if (rows >= 1e3) return `${formatNumber(rows / 1e3, 'es', 0)} k`;
  return formatNumber(rows, 'es');
}

// ---------------------------------------------------------------------------
// Detailed run log (generated on demand, deterministic per run)
// ---------------------------------------------------------------------------

function runLog(
  run: MockRun,
  plan: MockPlan,
  server: MockServer | undefined,
  phases: RunDetailDto['phases'],
  settings: SettingsDto,
): RunLogLineDto[] {
  const random = createRandom(seedOf(run.runId));
  const out: RunLogLineDto[] = [];
  const host = server?.host ?? '?';
  const access = server?.accessConfigs.find((a) => a.kind === plan.source.access);
  const port = access && access.kind !== 'local' ? access.port : undefined;
  const size = plan.resource.sizeBytes ?? 1e9;
  const version = plan.versions.find((v) => v.id === run.versionId);
  const options = plan.options ?? DEFAULT_OPTIONS;
  for (const ph of phases) {
    const start = Date.parse(ph.startedAt);
    const lines: [RunLogLineDto['level'], string][] = [];
    switch (ph.phase) {
      case 'preparing':
        lines.push(['info', `Inicio de la copia (${TRIGGER_ES[run.trigger]}) · intento ${run.attempt}`]);
        lines.push(['debug', `Staging: ${settings.stagingPath}/${run.runId}`]);
        lines.push(['info', `Conectando con ${host}${port ? `:${port}` : ''} (${plan.source.access})`]);
        if (ph.outcome !== 'failed') {
          lines.push(['info', `Conectado: ${server?.versions[plan.source.kind === 'database' ? 'mysql' : 'sftp'] ?? 'ok'} en ${Math.round(between(random, 2, 40))} ms`]);
          lines.push(['debug', 'PowerGuard: impedir reposo mientras dure la copia']);
        }
        break;
      case 'extracting':
        if (plan.source.kind === 'database') {
          lines.push(['info', `Volcando ${plan.source.database} (${plan.resource.itemCount ?? 0} tablas, transacción consistente)`]);
          for (const t of plan.breakdown.slice(0, 7)) {
            lines.push(['debug', `Volcando \`${t.label}\` · ${formatBytes(t.bytes, 'es')}${t.items ? ` · ${formatNumber(t.items, 'es')} filas` : ''}`]);
          }
          if (plan.source.selection.structureOnly.length > 0) {
            lines.push(['info', `Solo estructura: ${plan.source.selection.structureOnly.join(', ')}`]);
          }
        } else {
          lines.push(['info', `Listando ${plan.source.root} (${plan.source.exclude.length} exclusiones)`]);
          lines.push(['info', `${formatNumber(plan.resource.itemCount ?? 0, 'es')} ficheros seleccionados · ${formatBytes(size, 'es')}`]);
          for (const s of plan.itemSamples.slice(0, 4)) lines.push(['debug', `Descargando ${s}`]);
          if (random() < 0.4) lines.push(['warn', 'Saltado un enlace simbólico fuera de la raíz (follow_symlinks = false)']);
        }
        break;
      case 'compressing':
        lines.push(['info', `Comprimiendo con ${options.method === 'zstd' ? 'Zstd' : 'Deflate'} nivel ${options.compressionLevel}`]);
        if (version) {
          lines.push(['info', `Comprimido: ${formatBytes(version.originalSize, 'es')} → ${formatBytes(version.storedSize, 'es')} (${Math.round((1 - version.storedSize / version.originalSize) * 100)} % de ahorro)`]);
        }
        break;
      case 'verifying':
        lines.push(['info', 'Verificando el zip (CRC de cada entrada + SHA-256 del fichero)']);
        if (version) lines.push(['debug', `SHA-256 ${version.sha256}`]);
        break;
      case 'storing':
        if (version) lines.push(['info', `Guardado en ${platformWording('Este Mac')}: ${version.file} (.sha256 + rename atómico)`]);
        break;
      case 'cataloging':
        if (version) lines.push(['info', `Versión registrada: ${version.file}`]);
        break;
      case 'retention':
        lines.push(['info', `Retención: ${ruleLabel(plan, 'rules')}`]);
        break;
      case 'cleanup':
        lines.push(['debug', `Staging vaciado: ${settings.stagingPath}/${run.runId}`]);
        lines.push(['info', `Fin de la copia en ${formatDuration(run.endedAt !== undefined ? run.endedAt - run.startedAt : 0, 'es')}`]);
        break;
    }
    if (ph.outcome === 'failed') lines.push(['error', run.error ?? 'Error']);
    if (ph.outcome === 'cancelled') lines.push(['warn', 'Cancelada por el usuario; limpiando staging']);
    const step = Math.max(1, ph.durationMs / Math.max(1, lines.length));
    lines.forEach(([level, message], i) => out.push({ ts: iso(start + i * step), level, message }));
  }
  return out;
}
