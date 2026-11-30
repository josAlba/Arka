/**
 * Fabricates a credible past for the mock: every scheduled fire of the last
 * ~90 days becomes a run (a few fail, some are retried, a few are manual), every
 * success a version, and retention is replayed after each success with the
 * plan's own policy — so the ghosts of the log match the policy (SDD §7.2).
 * Everything lands in the activity journal (SDD §8.2).
 *
 * Strings here are DATA produced by the backend (log messages, deletion
 * reasons), not UI copy — the real backend sends them too.
 */
import type { ActivityDto, RunPhase, RunPhaseDto, VersionDto } from '../contracts';
import { formatBytes, formatDuration } from '../format';
import { firesBetween } from '../schedule';
import { between, hex, type Random } from './random';
import { evaluateRetention, hasRules } from '../retention';
import { DAY, HOUR, MINUTE, type MockPlan, type MockRun, type MockWorld } from './world';

/** Share of the run's wall time spent in each phase (sums 1). */
export const PHASES: readonly (readonly [RunPhase, number])[] = [
  ['preparing', 0.05],
  ['extracting', 0.47],
  ['compressing', 0.28],
  ['verifying', 0.1],
  ['storing', 0.02],
  ['cataloging', 0.02],
  ['retention', 0.03],
  ['cleanup', 0.03],
];

/** "durante la extracción" — phase names inside backend messages. */
export const PHASE_ES: Record<RunPhase, string> = {
  preparing: 'la preparación',
  extracting: 'la extracción',
  compressing: 'la compresión',
  verifying: 'la verificación',
  storing: 'el guardado',
  cataloging: 'el catálogo',
  retention: 'la retención',
  cleanup: 'la limpieza',
};

const iso = (ms: number) => new Date(ms).toISOString();

export function stamp(ms: number): string {
  const d = new Date(ms);
  const p = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}_${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}

export function slugOf(resource: { kind: 'database' | 'files'; title: string }): string {
  const base = resource.title.replace(/^\/+/, '').replace(/[^a-zA-Z0-9]+/g, '-').replace(/-+$/, '') || 'root';
  return `${resource.kind === 'database' ? 'db' : 'fs'}-${base}`;
}

export function makeVersion(args: {
  random: Random;
  plan: Pick<MockPlan, 'resource' | 'contentsLabel' | 'ratio' | 'name'> & Partial<Pick<MockPlan, 'options'>>;
  serverName: string;
  repositoryPath: string;
  at: number;
  durationMs: number;
  trigger: VersionDto['trigger'];
  sizeJitter?: number;
  /** Older copies of a growing source are a bit smaller. */
  growth?: number;
}): VersionDto {
  const { random, plan, serverName, repositoryPath, at } = args;
  const r = plan.resource;
  const base = (r.sizeBytes ?? 1e9) * (args.growth ?? 1);
  const original = Math.round(base * (1 - (args.sizeJitter ?? 0) * random()));
  // An incremental task (ADR-013): its version is a tree naming chunks, and it stores only what
  // changed (here 0,4–3 % of the source).
  const incremental = plan.options?.format === 'dedup' && r.kind === 'files';
  const file = incremental ? `${stamp(at)}.tree.zst` : `${stamp(at)}.zip`;
  // The same draws as a zip version, in the same order (the rest of the story stays the same).
  const id = `ver-${hex(random, 12)}`;
  const jitter = between(random, 0.96, 1.04);
  const changed = incremental ? 0.004 + ((jitter - 0.96) / 0.08) * 0.026 : 0;
  const newRaw = Math.round(original * changed);
  const newStored = Math.round(newRaw * 0.9) + 180_000;
  const files = r.itemCount ?? 1_000;
  const filesRead = Math.max(1, Math.round(files * changed * 1.5));
  return {
    id,
    planId: r.id,
    planName: plan.name,
    serverId: r.serverId,
    serverName,
    kind: r.kind,
    createdAt: iso(at),
    file,
    absolutePath: `${repositoryPath}/${serverName}/${slugOf(r)}/${file}`,
    originalSize: original,
    storedSize: incremental ? newStored : Math.round(original * plan.ratio * jitter),
    sha256: hex(random, 64),
    durationMs: args.durationMs,
    contents: plan.contentsLabel,
    pinned: false,
    status: 'available',
    trigger: args.trigger,
    warnings: 0,
    ...(incremental
      ? {
          format: 'dedup' as const,
          dedup: {
            logicalBytes: original,
            newRawBytes: newRaw,
            newStoredBytes: newStored,
            reusedBytes: original - newRaw,
            filesRead,
            filesReused: Math.max(0, files - filesRead),
            chunksTotal: Math.max(1, Math.round(original / 1_048_576)),
            chunksNew: Math.max(1, Math.round(newRaw / 1_048_576)),
            keyId: 'a1b2c3d4e5f60718',
            fullRead: false,
          },
        }
      : {}),
  };
}

/** Phase records of a run that took `durationMs` (and maybe failed in `failPhase`). */
export function phaseRecords(
  random: Random,
  startedAt: number,
  durationMs: number,
  failPhase?: RunPhase,
  /** Exact duration of the failed phase (e.g. a 10 s connection timeout). */
  failDurationMs?: number,
): RunPhaseDto[] {
  const out: RunPhaseDto[] = [];
  const shares = PHASES.map(([p, s]) => [p, s * between(random, 0.75, 1.25)] as const);
  const total = shares.reduce((s, [, x]) => s + x, 0);
  let t = startedAt;
  for (const [phase, share] of shares) {
    const d = Math.max(120, Math.round((durationMs * share) / total));
    const failed = phase === failPhase;
    out.push({ phase, startedAt: iso(t), durationMs: failed ? (failDurationMs ?? Math.round(d * between(random, 0.2, 0.8))) : d, outcome: failed ? 'failed' : 'succeeded' });
    t += d;
    if (failed) break;
  }
  return out;
}

// ---------------------------------------------------------------------------
// Activity journal
// ---------------------------------------------------------------------------

export class ActivityLog {
  private nextId: number;
  constructor(private readonly world: MockWorld) {
    this.nextId = (world.activity.at(-1)?.id ?? 0) + 1;
  }

  add(entry: Omit<ActivityDto, 'id' | 'ts'> & { at: number }): ActivityDto {
    const { at, ...rest } = entry;
    const dto: ActivityDto = { id: this.nextId++, ts: iso(at), ...rest };
    this.world.activity.push(dto);
    return dto;
  }

  /** Sorts the journal chronologically and re-numbers ids (after the history is built). */
  finalize(): void {
    this.world.activity.sort((a, b) => (a.ts < b.ts ? -1 : a.ts > b.ts ? 1 : a.id - b.id));
    this.world.activity.forEach((a, i) => {
      a.id = i + 1;
    });
    this.nextId = this.world.activity.length + 1;
  }
}

export const TRIGGER_ES: Record<VersionDto['trigger'], string> = { manual: 'manual', scheduled: 'programada', retry: 'reintento' };

export function runStartedMessage(plan: MockPlan, trigger: VersionDto['trigger']): string {
  return `Inicio de la copia ${TRIGGER_ES[trigger]} de ${plan.name}`;
}

export function runSucceededMessage(plan: MockPlan, v: VersionDto): string {
  return `Copia correcta de ${plan.name}: ${formatBytes(v.originalSize, 'es')} → ${formatBytes(v.storedSize, 'es')} en ${formatDuration(v.durationMs, 'es')}`;
}

export function runFailedMessage(plan: MockPlan, phase: RunPhase, error: string): string {
  return `La copia de ${plan.name} falló durante ${PHASE_ES[phase]}. ${error}`;
}

/** "últimas 7", "GFS 7·4·6·1", "máximo 120 GB" — the rule that deleted a version. */
export function ruleLabel(plan: MockPlan, cause: 'rules' | 'quota'): string {
  const p = plan.retention;
  if (cause === 'quota' && p.maxTotalBytes !== undefined) return `máximo ${formatBytes(p.maxTotalBytes, 'es')}`;
  const parts: string[] = [];
  if (p.keepLast !== undefined) parts.push(`últimas ${p.keepLast}`);
  if (p.keepWithinDays !== undefined) parts.push(`últimos ${p.keepWithinDays} días`);
  if (p.gfs) parts.push(`GFS ${p.gfs.daily}·${p.gfs.weekly}·${p.gfs.monthly}·${p.gfs.yearly}`);
  return parts.join(' + ') || 'conservar todo';
}

/**
 * Retention pass after a successful copy: marks ghosts, records the reason and
 * journals each deletion. Returns whether the size quota is exceeded.
 */
export function applyRetention(plan: MockPlan, at: number, log: ActivityLog): boolean {
  const available = plan.versions.filter((v) => v.status === 'available');
  if (!hasRules(plan.retention) && plan.retention.maxTotalBytes === undefined) return false;
  const outcome = evaluateRetention(
    plan.retention,
    available.map((v) => ({ id: v.id, at: Date.parse(v.createdAt), bytes: v.storedSize, pinned: v.pinned })),
    at,
  );
  for (const v of available) {
    const cause = outcome.deleted.get(v.id);
    if (!cause) continue;
    v.status = 'deleted';
    v.deletedReason = `Retención: ${ruleLabel(plan, cause)}`;
    log.add({
      at: at + 2_000,
      category: 'retention',
      level: 'info',
      serverId: plan.resource.serverId,
      planId: plan.resource.id,
      versionId: v.id,
      message: `Eliminada ${v.file} (${formatBytes(v.storedSize, 'es')}) · regla: ${ruleLabel(plan, cause)}`,
    });
  }
  if (outcome.quotaExceeded && plan.retention.maxTotalBytes !== undefined) {
    log.add({
      at: at + 2_500,
      category: 'retention',
      level: 'warn',
      serverId: plan.resource.serverId,
      planId: plan.resource.id,
      message: `${plan.name} ocupa ${formatBytes(outcome.keptBytes, 'es')}: no cabe en ${formatBytes(plan.retention.maxTotalBytes, 'es')} sin bajar de ${plan.retention.minKeep} copias`,
    });
  }
  return outcome.quotaExceeded;
}

// ---------------------------------------------------------------------------
// History of one plan
// ---------------------------------------------------------------------------

export interface HistorySpec {
  /** Start of the fabricated history (ms). */
  from: number;
  /** End (exclusive): now, or when the plan was paused. */
  to: number;
  /** Fires at/after this instant fail with `outageError` (server down). */
  outageFrom?: number;
  outageError?: string;
  /** Pin the version created closest to this instant. */
  pinAround?: number;
  /** Mark the n-th newest available version as corrupt. */
  corruptIndex?: number;
}

export function buildPlanHistory(args: {
  random: Random;
  world: MockWorld;
  plan: MockPlan;
  serverName: string;
  spec: HistorySpec;
  log: ActivityLog;
  failureMessage: (phase: RunPhase) => string;
}): void {
  const { random, world, plan, serverName, spec, log } = args;
  const fires = firesBetween(plan.schedule, spec.from, spec.to, 4_000, plan.anchor).map((at) => ({ at, trigger: 'scheduled' as VersionDto['trigger'] }));
  // A handful of manual copies in between.
  const manual = Math.round((spec.to - spec.from) / (18 * DAY));
  for (let i = 0; i < manual; i++) fires.push({ at: spec.from + random() * (spec.to - spec.from), trigger: 'manual' });
  fires.sort((a, b) => a.at - b.at);

  const baseDuration = ((plan.resource.sizeBytes ?? 1e9) / plan.throughputBps) * 1000 * 1.25;
  const pinTarget = spec.pinAround;
  let pinned = false;

  const runOnce = (at: number, trigger: VersionDto['trigger'], attempt: number): boolean => {
    const jitter = between(random, 0, 50_000);
    const startedAt = at + jitter;
    const outage = spec.outageFrom !== undefined && at >= spec.outageFrom;
    const fails = outage || random() < plan.failRate;
    const durationMs = Math.round(outage ? 10_000 : baseDuration * between(random, 0.85, 1.2));
    const runId = `run-${hex(random, 10)}`;
    const run: MockRun = {
      runId,
      planId: plan.resource.id,
      serverId: plan.resource.serverId,
      trigger,
      state: fails ? 'failed' : 'succeeded',
      attempt,
      startedAt,
      endedAt: startedAt + durationMs,
      phases: [],
      warnings: 0,
    };
    log.add({ at: startedAt, category: 'run', level: 'info', serverId: run.serverId, planId: run.planId, runId, message: runStartedMessage(plan, trigger) });
    if (fails) {
      const phase: RunPhase = outage ? 'preparing' : random() < 0.75 ? 'extracting' : 'verifying';
      run.phases = phaseRecords(random, startedAt, durationMs, phase, outage ? 10_000 : undefined);
      run.error = outage ? (spec.outageError ?? 'Sin respuesta del servidor.') : args.failureMessage(phase);
      run.endedAt = Date.parse(run.phases.at(-1)?.startedAt ?? iso(startedAt)) + (run.phases.at(-1)?.durationMs ?? 0);
      log.add({ at: run.endedAt, category: 'run', level: 'error', serverId: run.serverId, planId: run.planId, runId, message: runFailedMessage(plan, phase, run.error) });
      world.runs.push(run);
      plan.resource.lastRun = { at: iso(run.endedAt), outcome: 'failed', durationMs: run.endedAt - startedAt, error: run.error };
      return false;
    }
    run.phases = phaseRecords(random, startedAt, durationMs);
    const endedAt = startedAt + run.phases.reduce((s, p) => s + p.durationMs, 0);
    run.endedAt = endedAt;
    const age = (spec.to - at) / DAY;
    const v = makeVersion({
      random,
      plan,
      serverName,
      repositoryPath: world.local.repositoryPath,
      at: endedAt,
      durationMs: endedAt - startedAt,
      trigger,
      sizeJitter: 0.02,
      growth: 1 - Math.min(0.35, age * 0.0016),
    });
    if (pinTarget !== undefined && !pinned && at >= pinTarget) {
      v.pinned = true;
      pinned = true;
    }
    plan.versions.unshift(v);
    run.versionId = v.id;
    world.runs.push(run);
    log.add({ at: endedAt, category: 'run', level: 'info', serverId: run.serverId, planId: run.planId, runId, versionId: v.id, message: runSucceededMessage(plan, v) });
    plan.quotaExceeded = applyRetention(plan, endedAt, log);
    plan.resource.lastRun = { at: iso(endedAt), outcome: 'succeeded', durationMs: endedAt - startedAt };
    return true;
  };

  for (const fire of fires) {
    const ok = runOnce(fire.at, fire.trigger, 1);
    const outage = spec.outageFrom !== undefined && fire.at >= spec.outageFrom;
    // Transient failures are retried 10 minutes later (BackupOptions.retries).
    if (!ok && !outage && plan.options.retries > 0) runOnce(fire.at + 10 * MINUTE, 'retry', 2);
  }

  if (spec.corruptIndex !== undefined) {
    const v = plan.versions.filter((x) => x.status === 'available' && !x.pinned)[spec.corruptIndex];
    if (v) {
      v.status = 'corrupt';
      log.add({
        at: Date.parse(v.createdAt) + 3 * HOUR,
        category: 'system',
        level: 'error',
        serverId: plan.resource.serverId,
        planId: plan.resource.id,
        versionId: v.id,
        message: `Verificación periódica: ${v.file} no coincide con su SHA-256. El fichero está dañado.`,
      });
    }
  }
}
