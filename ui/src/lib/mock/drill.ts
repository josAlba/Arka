/**
 * Mock of the restore drills (SDD §10.11): the settings, a history seeded from the
 * story (the latest version of most tasks tested a few days ago; one that failed), and
 * "Probar restauración" simulated through its phases. The drill of a corrupt or missing
 * version fails; one kept only in a locked encrypted copy is skipped.
 */
import type { PageDto, VersionDto } from '../contracts';
import type {
  ActiveDrillDto,
  DrillDto,
  DrillMethod,
  DrillPhase,
  DrillSettingsDto,
  DrillStatusDto,
  ListDrillsQuery,
  PlanDrillDto,
  ReportDrillsDto,
  SetPlanDrillInput,
  TestServerChoiceDto,
  PlanCadenceDto,
  UpdateDrillSettingsInput,
  VersionDrillDto,
} from '../contracts-drill';
import { BackendError } from '../errors';
import type { MockPlan, MockWorld } from './world';

const DAY = 86_400_000;
/** How long each phase of a simulated drill lasts. */
const PHASE_MS: Record<Exclude<DrillPhase, 'queued' | 'waiting'>, number> = {
  fetching: 900,
  restoring: 1_800,
  checking: 900,
  cleanup: 300,
};
const ORDER: DrillPhase[] = ['fetching', 'restoring', 'checking', 'cleanup'];

interface Running extends ActiveDrillDto {
  /** When the current phase started (ms). */
  phaseAt: number;
}

interface PlanSettings {
  cadence: PlanCadenceDto;
  testServer: TestServerChoiceDto;
}

export class MockDrill {
  private enabled = true;
  private everyDays = 30;
  private testServerId: string | undefined;
  private readonly own = new Map<string, PlanSettings>();
  private readonly history: DrillDto[] = [];
  private readonly active: Running[] = [];
  private seq = 0;
  /** Versions whose only readable copy is encrypted and locked (the e2e set it). */
  readonly locked = new Set<string>();
  /** Versions whose restore does not match their index (the e2e set it). */
  readonly failing = new Set<string>();
  /** A drill failed (the notification centre opens a critical alert). */
  onFailed: ((drill: DrillDto, versionCreatedAt: string) => void) | undefined;

  constructor(
    private readonly world: MockWorld,
    private readonly invalidate: (keys: string[][]) => void,
    now: number,
    seed: boolean,
  ) {
    if (seed) this.seed(now);
  }

  private plans(): MockPlan[] {
    return this.world.plans;
  }

  private allPlans(): MockPlan[] {
    return [...this.world.plans, ...this.world.deletedPlans];
  }

  private planOf(versionId: string): { plan: MockPlan; version: VersionDto } | undefined {
    for (const plan of this.allPlans()) {
      const version = plan.versions.find((v) => v.id === versionId);
      if (version) return { plan, version };
    }
    return undefined;
  }

  private serverName(serverId: string): string {
    return this.world.servers.find((s) => s.id === serverId)?.name ?? '';
  }

  private methodOf(plan: MockPlan): DrillMethod {
    if (plan.resource.kind === 'files') return 'fileSample';
    const own = this.own.get(plan.resource.id)?.testServer;
    const test = own?.mode === 'server' ? own.serverId : own?.mode === 'none' ? undefined : this.testServerId;
    return test ? 'testServer' : 'sqlite';
  }

  private totalOf(plan: MockPlan): number {
    return plan.resource.kind === 'files' ? Math.max(1, plan.resource.itemCount ?? 120) : Math.max(1, Math.min(60, plan.resource.itemCount ?? 12));
  }

  /**
   * The story: the last version of every enabled task tested a few days ago, one failure and
   * one reduced check; the disabled task was never tested. Every enabled task is tested so the
   * newest rows of the Registro carry a drill at any time of day: an hourly task fills its
   * first page between two daily copies.
   */
  private seed(now: number): void {
    const plans = this.plans().filter((p) => p.versions.some((v) => v.status === 'available'));
    plans.forEach((plan, i) => {
      const available = plan.versions.filter((v) => v.status === 'available');
      const latest = available[0];
      if (!latest || !plan.resource.enabled) return;
      const at = now - (3 + i) * DAY + 2 * 3_600_000;
      const failed = i === 2;
      const total = this.totalOf(plan);
      const checked = plan.resource.kind === 'files' ? Math.min(total, Math.max(50, Math.ceil(total * 0.05))) : total;
      this.record({
        plan,
        version: latest,
        at,
        trigger: 'scheduled',
        method: this.methodOf(plan),
        outcome: failed ? 'failed' : 'passed',
        ...(failed ? { reason: 'La tabla `sessions` tiene 1.204 filas y la copia tenía 1.312' } : {}),
        checked,
        total,
        reduced: i === 1,
        findings: failed ? ['La tabla `sessions` tiene 1.204 filas y la copia tenía 1.312'] : [],
      });
    });
  }

  private record(r: {
    plan: MockPlan;
    version: VersionDto;
    at: number;
    trigger: DrillDto['trigger'];
    method: DrillMethod;
    outcome: DrillDto['outcome'];
    reason?: string;
    checked: number;
    total: number;
    reduced: boolean;
    findings: string[];
    durationMs?: number;
  }): DrillDto {
    const duration = r.durationMs ?? 42_000;
    const dto: DrillDto = {
      id: `drill-${++this.seq}`,
      versionId: r.version.id,
      planId: r.plan.resource.id,
      planName: r.plan.name,
      serverName: this.serverName(r.plan.resource.serverId),
      trigger: r.trigger,
      method: r.method,
      outcome: r.outcome,
      ...(r.reason ? { reason: r.reason } : {}),
      checked: r.checked,
      total: r.total,
      reduced: r.reduced,
      findings: r.findings,
      startedAt: new Date(r.at - duration).toISOString(),
      finishedAt: new Date(r.at).toISOString(),
      durationMs: duration,
    };
    this.history.push(dto);
    return dto;
  }

  private latestOf(versionId: string): DrillDto | undefined {
    let best: DrillDto | undefined;
    for (const d of this.history) if (d.versionId === versionId && (!best || d.finishedAt > best.finishedAt)) best = d;
    return best;
  }

  /** The last drill of every version (rows of the Registro, timeline). */
  decorate<T extends VersionDto>(versions: T[]): T[] {
    return versions.map((v) => {
      const d = this.latestOf(v.id);
      if (!d) return v;
      const drill: VersionDrillDto = {
        drillId: d.id,
        outcome: d.outcome,
        ...(d.reason ? { reason: d.reason } : {}),
        method: d.method,
        reduced: d.reduced,
        checked: d.checked,
        total: d.total,
        finishedAt: d.finishedAt,
      };
      return { ...v, drill };
    });
  }

  start(versionId: string, now: number): string {
    const existing = this.active.find((a) => a.versionId === versionId);
    if (existing) return existing.drillId;
    const found = this.planOf(versionId);
    if (!found) throw new BackendError('not_found', 'errors.notFound');
    if (found.version.status === 'deleted') throw new BackendError('unavailable', 'errors.unavailable');
    const id = `drill-${++this.seq}`;
    this.active.push({
      drillId: id,
      versionId,
      planId: found.plan.resource.id,
      trigger: 'manual',
      phase: 'queued',
      done: 0,
      phaseAt: now,
    });
    this.invalidate([['drills']]);
    return id;
  }

  cancel(drillId: string): void {
    const i = this.active.findIndex((a) => a.drillId === drillId);
    if (i < 0) throw new BackendError('not_found', 'errors.notFound');
    this.active.splice(i, 1);
    this.invalidate([['drills']]);
  }

  /** Advances the running drill (one at a time). */
  tick(now: number): void {
    const run = this.active[0];
    if (!run) return;
    if (run.phase === 'queued') {
      this.next(run, 'fetching', now);
      run.startedAt = new Date(now).toISOString();
      return;
    }
    const phase = run.phase as Exclude<DrillPhase, 'queued' | 'waiting'>;
    const elapsed = now - run.phaseAt;
    const length = PHASE_MS[phase];
    if (run.total) run.done = Math.min(run.total, Math.round((run.total * elapsed) / length));
    if (elapsed < length) return;
    const after = ORDER[ORDER.indexOf(phase) + 1];
    if (after) {
      this.next(run, after, now);
      return;
    }
    this.finish(run, now);
  }

  private next(run: Running, phase: DrillPhase, now: number): void {
    run.phase = phase;
    run.phaseAt = now;
    run.done = 0;
    const found = this.planOf(run.versionId);
    if (phase === 'restoring' && found) run.total = this.totalOf(found.plan);
    else delete run.total;
    this.invalidate([['drills']]);
  }

  private finish(run: Running, now: number): void {
    this.active.shift();
    const found = this.planOf(run.versionId);
    if (found) {
      const { plan, version } = found;
      const total = this.totalOf(plan);
      const damaged = version.status === 'corrupt' || version.status === 'missing' || this.failing.has(version.id);
      const locked = this.locked.has(version.id);
      const checked = plan.resource.kind === 'files' ? Math.min(total, Math.max(50, Math.ceil(total * 0.05))) : total;
      const reason = damaged
        ? plan.resource.kind === 'files'
          ? 'El fichero `config/app.php` no coincide con su huella del índice'
          : 'La tabla `orders` tiene 3 filas y la copia tenía 4'
        : locked
          ? 'destinationLocked'
          : undefined;
      const recorded = this.record({
        plan,
        version,
        at: now,
        trigger: run.trigger,
        method: this.methodOf(plan),
        outcome: locked ? 'skipped' : damaged ? 'failed' : 'passed',
        ...(reason ? { reason } : {}),
        checked: locked ? 0 : checked,
        total,
        reduced: false,
        findings: locked ? ['El destino Pendrive azul está bloqueado: hace falta su contraseña'] : damaged && reason ? [reason] : [],
        durationMs: run.startedAt ? now - Date.parse(run.startedAt) : 4_000,
      });
      if (recorded.outcome === 'failed') this.onFailed?.(recorded, version.createdAt);
    }
    this.invalidate([['drills'], ['versions'], ['plan'], ['activity'], ['daily']]);
  }

  status(): DrillStatusDto {
    return {
      drills: this.active.map((a) => {
        const out: ActiveDrillDto = {
          drillId: a.drillId,
          versionId: a.versionId,
          planId: a.planId,
          trigger: a.trigger,
          phase: a.phase,
          done: a.done,
        };
        if (a.total !== undefined) out.total = a.total;
        if (a.startedAt) out.startedAt = a.startedAt;
        return out;
      }),
    };
  }

  list(query: ListDrillsQuery): PageDto<DrillDto> {
    const size = query.pageSize ?? 50;
    const page = query.page ?? 0;
    const all = this.history
      .filter((d) => !query.planId || d.planId === query.planId)
      .filter((d) => !query.versionId || d.versionId === query.versionId)
      .sort((a, b) => b.finishedAt.localeCompare(a.finishedAt));
    return { items: all.slice(page * size, page * size + size), total: all.length, offset: page * size };
  }

  settings(now: number): DrillSettingsDto {
    const lastOf = (planId: string) => {
      let at: string | undefined;
      for (const d of this.history) if (d.planId === planId && (!at || d.finishedAt > at)) at = d.finishedAt;
      return at;
    };
    const plans: PlanDrillDto[] = this.plans()
      .map((p) => {
        const own = this.own.get(p.resource.id) ?? { cadence: { mode: 'inherit' as const }, testServer: { mode: 'inherit' as const } };
        const days = own.cadence.mode === 'off' ? undefined : own.cadence.mode === 'every' ? own.cadence.everyDays : this.enabled ? this.everyDays : undefined;
        const last = lastOf(p.resource.id);
        const out: PlanDrillDto = {
          planId: p.resource.id,
          planName: p.name,
          serverId: p.resource.serverId,
          serverName: this.serverName(p.resource.serverId),
          kind: p.resource.kind,
          cadence: own.cadence,
          testServer: own.testServer,
        };
        if (days !== undefined) {
          out.effectiveEveryDays = days;
          out.nextDueAt = new Date(Math.max(now, last ? Date.parse(last) + days * DAY : now)).toISOString();
        }
        if (last) out.lastDrillAt = last;
        return out;
      })
      .sort((a, b) => `${a.serverName} ${a.planName}`.localeCompare(`${b.serverName} ${b.planName}`, 'es'));
    const testServers = this.world.servers
      .map((s) => ({
        serverId: s.id,
        name: s.name,
        engines: [
          ...(s.accessConfigs.some((a) => a.kind === 'mysql') ? (['mysql'] as const) : []),
          ...(s.accessConfigs.some((a) => a.kind === 'postgres') ? (['postgres'] as const) : []),
        ],
      }))
      .filter((s) => s.engines.length > 0)
      .sort((a, b) => a.name.localeCompare(b.name, 'es'));
    const out: DrillSettingsDto = {
      enabled: this.enabled,
      everyDays: this.everyDays,
      windowStartHour: this.world.settings.verification?.windowStartHour ?? 1,
      windowEndHour: this.world.settings.verification?.windowEndHour ?? 6,
      plans,
      testServers,
    };
    if (this.testServerId) out.testServerId = this.testServerId;
    return out;
  }

  updateSettings(input: UpdateDrillSettingsInput): void {
    if (!Number.isInteger(input.everyDays) || input.everyDays < 1 || input.everyDays > 365) {
      throw new BackendError('validation', 'errors.validation.invalidValue');
    }
    this.enabled = input.enabled;
    this.everyDays = input.everyDays;
    this.testServerId = input.testServerId;
    this.invalidate([['drills'], ['activity']]);
  }

  setPlan(input: SetPlanDrillInput): void {
    const plan = this.plans().find((p) => p.resource.id === input.planId);
    if (!plan) throw new BackendError('not_found', 'errors.notFound');
    if (input.testServer.mode === 'server' && input.testServer.serverId === plan.resource.serverId) {
      throw new BackendError('validation', 'errors.validation.invalidValue');
    }
    if (input.cadence.mode === 'inherit' && input.testServer.mode === 'inherit') this.own.delete(input.planId);
    else this.own.set(input.planId, { cadence: input.cadence, testServer: input.testServer });
    this.invalidate([['drills'], ['activity']]);
  }

  /** The drills of a period of the report. */
  report(from: number, to: number): ReportDrillsDto {
    const out: ReportDrillsDto = { passed: 0, failed: 0, skipped: 0, reduced: 0, failures: [] };
    for (const d of this.history) {
      const at = Date.parse(d.finishedAt);
      if (at < from || at >= to) continue;
      if (d.outcome === 'passed') {
        out.passed += 1;
        if (d.reduced) out.reduced += 1;
      } else if (d.outcome === 'failed') {
        out.failed += 1;
        const version = this.planOf(d.versionId)?.version;
        out.failures.push({
          planId: d.planId,
          planName: d.planName,
          serverName: d.serverName,
          versionCreatedAt: version?.createdAt ?? d.startedAt,
          reason: d.reason ?? '',
          at: d.finishedAt,
        });
      } else out.skipped += 1;
    }
    return out;
  }
}
