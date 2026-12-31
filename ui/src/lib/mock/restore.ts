/**
 * Restores of the mock backend (SDD §6.12, §10.7, §14.9): the lanes of a server, the contents
 * of a version (tables of a dump, a lazy file tree), the preview (problems, conflicts, what
 * would be written) and jobs that walk every item through Preparing → SafetyBackup → Fetching
 * → Verifying → Restoring → Validating → Cleanup with progress, a log and the safety backup
 * (real copies of the engine, pinned afterwards). Some jobs fail partially (every third one).
 *
 * Pure with respect to time: `tick(now)` is driven from outside, like the engine.
 */
import { platformWording } from '@/lib/platform';
import type {
  ConflictPolicy,
  PageDto,
  PageRequestDto,
  ResourceKind,
  RestoreDetailDto,
  RestoreFilterDto,
  RestoreItemDto,
  RestoreItemInputDto,
  RestoreItemPreviewDto,
  RestoreItemState,
  RestorePhase,
  RestorePhaseRecordDto,
  RestorePlanDto,
  RestorePreviewDto,
  RestorePreviewRequestDto,
  RestoreProgressDto,
  RestoreState,
  RestoreStateEvent,
  RestoreSummaryDto,
  RestoreTargetDto,
  RestoreTargetInputDto,
  RunLogLineDto,
  StartRestoreDto,
  VersionContentsDto,
  VersionDto,
} from '../contracts';
import { BackendError } from '../errors';
import { formatDuration, formatNumber } from '../format';
import { resolveAt } from '../restore-resolver';
import { Emitter } from './emitter';
import type { MockEngine } from './engine';
import { selectedByGlobs } from '../glob';
import { ActivityLog } from './history';
import { between, createRandom, hex, type Random } from './random';
import { filesUnder, listDatabases, listTables } from './sources';
import { DAY, HOUR, MINUTE, type MockPlan, type MockServer, type MockWorld } from './world';

const iso = (ms: number) => new Date(ms).toISOString();

/** Share of an item's run time per phase (Preparing and SafetyBackup are separate). */
const ITEM_PHASES: readonly (readonly [RestorePhase, number])[] = [
  ['fetching', 0.16],
  ['verifying', 0.1],
  ['restoring', 0.58],
  ['validating', 0.11],
  ['cleanup', 0.05],
];
const PREPARE_MS = 900;
/** Reported throughput / simulated throughput (the mock compresses time). */
const TIME_SCALE = 0.2;
const CANCEL_DELAY_MS = 600;

interface MockItem {
  dto: RestoreItemDto;
  input: RestoreTargetInputDto;
  /** Target server (absent: a folder of this Mac). */
  serverId?: string;
  bytesTotal: number;
  itemsTotal: number;
  /** Rows (database) or files that end up written. */
  restoredTotal: number;
  /** Run time of Fetching … Cleanup. */
  durationMs: number;
  /** 0..1 over Fetching … Cleanup. */
  fraction: number;
  failAt: number | null;
  throughputBps: number;
  wobble: number;
  samples: string[];
  createdDb: boolean;
}

interface MockJob {
  id: string;
  createdAt: number;
  startedAt?: number;
  finishedAt?: number;
  state: RestoreState;
  pointInTime?: string;
  safety: { enabled: boolean; runIds: string[]; versionIds: string[]; plans: string[] };
  /** Preparing → safety → items. */
  stage: 'preparing' | 'safety' | 'items' | 'done';
  stageStartedAt: number;
  items: MockItem[];
  log: RunLogLineDto[];
  cancelRequestedAt: number | null;
}

export class MockRestores {
  readonly progress = new Emitter<RestoreProgressDto[]>();
  readonly state = new Emitter<RestoreStateEvent>();

  private readonly jobs: MockJob[] = [];
  /** Databases created by restores ("Crear una BD nueva"), per server. */
  private readonly created = new Map<string, Set<string>>();
  private started = 0;
  private readonly random: Random;

  constructor(
    private readonly world: MockWorld,
    private readonly engine: MockEngine,
    seed: number,
    now: number,
  ) {
    this.random = createRandom(seed ^ 0x5eed);
    if (world.plans.length > 0) this.seedHistory(now);
  }

  // =========================================================================
  // Queries
  // =========================================================================

  plan(serverId: string, at: string | undefined, now: number): RestorePlanDto {
    const server = this.server(serverId);
    const lanes = this.world.plans
      .filter((p) => p.resource.serverId === serverId)
      .sort((a, b) => Number(a.resource.kind === 'files') - Number(b.resource.kind === 'files') || a.name.localeCompare(b.name))
      .map((p) => ({
        planId: p.resource.id,
        planName: p.name,
        kind: p.resource.kind,
        access: p.resource.access,
        title: p.resource.title,
        versions: p.versions
          .filter((v) => v.status !== 'deleted')
          .map((v) => ({
            id: v.id,
            createdAt: v.createdAt,
            storedSize: v.storedSize,
            originalSize: v.originalSize,
            pinned: v.pinned,
            status: v.status,
            restorable: v.status === 'available',
            contents: v.contents,
            warnings: v.warnings,
          }))
          .sort((a, b) => Date.parse(a.createdAt) - Date.parse(b.createdAt)),
      }));
    const t = at ? Date.parse(at) : now;
    const res = resolveAt(lanes, t);
    return structuredClone({
      serverId,
      serverName: server.name,
      at: iso(t),
      lanes: lanes.map((l) => {
        const picked = res.picked[l.planId];
        return picked ? { ...l, selectedVersionId: picked.id } : l;
      }),
      ...(res.gapSeconds !== undefined ? { gapSeconds: res.gapSeconds } : {}),
      gapWarning: res.warns,
    });
  }

  contents(versionId: string, dir: string | undefined): VersionContentsDto {
    const { plan, version } = this.version(versionId);
    const scale = version.originalSize / Math.max(1, plan.resource.sizeBytes ?? version.originalSize);
    if (plan.source.kind === 'database') {
      const tables = listTables(plan.resource.serverId, plan.source.database) ?? [];
      return structuredClone({
        versionId,
        kind: 'database' as const,
        database: plan.source.database,
        tables: tables.map((t) => ({ name: t.name, rows: Math.round((t.rows ?? 0) * scale), bytes: Math.round(t.sizeBytes * scale) })),
        dir: '',
        entries: [],
        totalFiles: 0,
        totalBytes: version.originalSize,
      });
    }
    const files = this.versionFiles(plan);
    const folder = (dir ?? '').replace(/^\/+|\/+$/g, '');
    const prefix = folder ? `${folder}/` : '';
    const children = new Map<string, { name: string; path: string; isDir: boolean; size: number; files: number; modifiedAt: string }>();
    for (const f of files) {
      if (!f.rel.startsWith(prefix)) continue;
      const rest = f.rel.slice(prefix.length);
      const slash = rest.indexOf('/');
      const name = slash === -1 ? rest : rest.slice(0, slash);
      const isDir = slash !== -1;
      const entry = children.get(name) ?? { name, path: `${prefix}${name}`, isDir, size: 0, files: 0, modifiedAt: iso(f.mtime) };
      entry.size += Math.round(f.bytes * scale);
      entry.files += 1;
      if (f.mtime > Date.parse(entry.modifiedAt)) entry.modifiedAt = iso(f.mtime);
      children.set(name, entry);
    }
    if (folder && children.size === 0) throw new Error('not_found');
    return structuredClone({
      versionId,
      kind: 'files' as const,
      tables: [],
      dir: folder,
      entries: [...children.values()].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name)),
      totalFiles: files.length,
      totalBytes: version.originalSize,
    });
  }

  /** Free space where a restore writes (the space watch fills it): `undefined` when not measured. */
  spaceAt: ((serverId: string | undefined, path: string) => { free: number; path: string } | undefined) | null = null;

  private withSpace(input: RestoreItemInputDto, item: RestoreItemPreviewDto): RestoreItemPreviewDto {
    if (item.problemKey || !this.spaceAt) return item;
    const t = input.target;
    const where = t.kind === 'database' ? this.spaceAt(t.serverId, '/var/lib/mysql') : t.kind === 'serverFiles' ? this.spaceAt(t.serverId, t.root) : this.spaceAt(undefined, t.path);
    if (!where) return item;
    return { ...item, freeBytes: Math.round(where.free), spacePath: where.path, insufficientSpace: item.bytes > where.free };
  }

  /** Whether a job still in progress writes where `input` would (StartRestore refuses it). */
  private busy(input: RestoreItemInputDto): boolean {
    const place = placeOf(input.target);
    return this.jobs.some(
      (j) => (j.state === 'queued' || j.state === 'running') && j.items.some((i) => (i.dto.state === 'pending' || i.dto.state === 'running') && samePlace(placeOf(i.dto.target), place)),
    );
  }

  preview(req: RestorePreviewRequestDto): RestorePreviewDto {
    const items = req.items.map((input, index) => {
      const item = this.previewItem(input, index);
      if (!item.problemKey && this.busy(input)) return { ...item, problemKey: 'errors.conflict.restoreTargetBusy' };
      return this.withSpace(input, item);
    });
    const ok = req.items.filter((_, i) => !items[i]?.problemKey);
    const overlap = overlapping(ok);
    const anyDestructiveWithTask = items.some((i) => !i.problemKey && i.destructive && i.safetyPlanId);
    return structuredClone({
      items,
      ...(overlap ? { problemKey: 'errors.validation.overlappingRestoreTargets' } : {}),
      safetyBackup: !overlap && req.safetyBackup && anyDestructiveWithTask,
      totalBytes: items.reduce((s, i) => s + i.bytes, 0),
    });
  }

  list(filter: RestoreFilterDto, req: PageRequestDto): PageDto<RestoreSummaryDto> {
    const all = [...this.jobs]
      .filter((j) => !filter.serverId || j.items.some((i) => i.serverId === filter.serverId))
      .sort((a, b) => b.createdAt - a.createdAt);
    return structuredClone({ items: all.slice(req.offset, req.offset + req.limit).map((j) => this.summary(j)), total: all.length, offset: req.offset });
  }

  detail(restoreId: string, now: number): RestoreDetailDto {
    const job = this.job(restoreId);
    const items = job.items.map((i) => {
      const dto = structuredClone(i.dto);
      const end = dto.phases.at(-1);
      if (end && !end.outcome) end.bytes = Math.round(i.bytesTotal * i.fraction);
      if (dto.state === 'running' && i.dto.phases[0]) dto.durationMs = now - Date.parse(i.dto.phases[0].startedAt);
      return dto;
    });
    return {
      summary: this.summary(job, now),
      items,
      safetyBackup: { enabled: job.safety.enabled, runIds: [...job.safety.runIds], versionIds: [...job.safety.versionIds] },
      logPath: `~/Library/Logs/Arka/runs/${job.id}.log`,
      log: structuredClone(job.log),
    };
  }

  /** Jobs queued or running (the quick panel of the menu bar). */
  active(now = Date.now()): RestoreSummaryDto[] {
    return this.jobs.filter((j) => j.state === 'queued' || j.state === 'running').map((j) => this.summary(j, now));
  }

  /** Resources with an item writing into them now (their line shows "Restaurando"). */
  restoringPlans(): Set<string> {
    const out = new Set<string>();
    for (const job of this.jobs) {
      if (job.state !== 'running') continue;
      for (const i of job.items) {
        // The safety backup copies the resource first: its line shows that copy.
        if (i.dto.state === 'running' && i.dto.resourcePlanId && i.dto.phase !== 'preparing' && i.dto.phase !== 'safetyBackup') out.add(i.dto.resourcePlanId);
      }
    }
    return out;
  }

  // =========================================================================
  // Commands
  // =========================================================================

  start(req: StartRestoreDto, now: number): string {
    if (req.items.length === 0) throw new Error('invalid_input');
    const preview = this.preview({ items: req.items, safetyBackup: req.safetyBackup });
    const bad = preview.items.find((i) => i.problemKey);
    if (bad?.problemKey === 'errors.conflict.restoreTargetBusy') throw new BackendError('restore_target_busy', 'errors.conflict.restoreTargetBusy');
    if (bad || preview.problemKey) throw new Error(bad?.problemKey === 'errors.validation.restoreNotConfirmed' ? 'invalid_input' : bad?.problemKey === 'errors.connector' ? 'connector' : 'invalid_input');
    const serial = this.started++;
    const id = `rst-${hex(this.random, 10)}`;
    const job: MockJob = {
      id,
      createdAt: now,
      startedAt: now,
      state: 'running',
      ...(req.pointInTime ? { pointInTime: req.pointInTime } : {}),
      safety: { enabled: preview.safetyBackup, runIds: [], versionIds: [], plans: [] },
      stage: 'preparing',
      stageStartedAt: now,
      items: [],
      log: [],
      cancelRequestedAt: null,
    };
    // Same server: database first, then files (SDD §6.12).
    const order = req.items
      .map((input, index) => ({ input, index }))
      .sort((a, b) => Number(this.kindOf(a.input) === 'files') - Number(this.kindOf(b.input) === 'files'));
    order.forEach(({ input, index }, k) => {
      const p = preview.items[index];
      if (!p) return;
      const item = this.makeItem(input, p);
      // Every third job of the session: its last item fails while writing.
      if (serial % 3 === 2 && k === order.length - 1) item.failAt = between(this.random, 0.45, 0.7);
      job.items.push(item);
    });
    job.safety.plans = [...new Set(preview.items.filter((p) => p.destructive && p.safetyPlanId).map((p) => p.safetyPlanId ?? ''))].filter(Boolean);
    this.jobs.push(job);
    this.line(job, now, 'info', `Restauración ${id}: ${job.items.length} elemento${job.items.length === 1 ? '' : 's'}${job.safety.enabled ? ' · con copia previa' : ''}`);
    for (const item of job.items) {
      this.openPhase(item, 'preparing', now);
      item.dto.state = 'running';
      this.line(job, now, 'info', `${this.itemLabel(item)}: preparando (${this.targetLabel(item.dto.target)})`);
      this.emitItem(job, item);
    }
    new ActivityLog(this.world).add({ at: now, category: 'restore', level: 'info', ...this.firstServer(job), message: `Restauración iniciada: ${this.title(job)}` });
    this.state.emit({ restoreId: id, state: 'queued' });
    this.state.emit({ restoreId: id, state: 'running' });
    this.invalidate(job);
    return id;
  }

  cancel(restoreId: string, now: number): void {
    const job = this.job(restoreId);
    if (job.state !== 'running' && job.state !== 'queued') return;
    if (job.cancelRequestedAt === null) job.cancelRequestedAt = now;
  }

  // =========================================================================
  // Simulation
  // =========================================================================

  tick(now: number, dt: number): void {
    let active = false;
    for (const job of this.jobs) {
      if (job.state !== 'running') continue;
      active = true;
      this.advance(job, now, dt);
    }
    if (active || this.progressShown) {
      const sample = this.activeProgress();
      this.progressShown = sample.length > 0;
      this.progress.emit(sample);
    }
  }

  private progressShown = false;

  activeProgress(): RestoreProgressDto[] {
    const out: RestoreProgressDto[] = [];
    for (const job of this.jobs) {
      if (job.state !== 'running') continue;
      for (const i of job.items) {
        if (i.dto.state !== 'running' || !i.dto.phase) continue;
        const writing = i.dto.phase === 'restoring';
        const done = Math.round(i.bytesTotal * i.fraction);
        const remaining = (1 - i.fraction) * i.durationMs;
        const share = Math.min(1, Math.max(0, (i.fraction - 0.26) / 0.58));
        out.push({
          restoreId: job.id,
          itemId: i.dto.id,
          ...(i.serverId ? { serverId: i.serverId } : {}),
          ...(i.dto.resourcePlanId ? { planId: i.dto.resourcePlanId } : {}),
          phase: i.dto.phase,
          bytesDone: done,
          bytesTotal: i.bytesTotal,
          itemsDone: Math.round(i.itemsTotal * share),
          itemsTotal: i.itemsTotal,
          throughputBps: i.dto.phase === 'preparing' || i.dto.phase === 'safetyBackup' || i.dto.phase === 'cleanup' ? 0 : Math.max(0, Math.round(i.throughputBps)),
          ...(i.dto.phase !== 'preparing' && i.dto.phase !== 'safetyBackup' ? { etaS: Math.max(0, Math.round(remaining / 1000)) } : {}),
          ...(writing && i.samples.length > 0 ? { currentItem: i.samples[Math.floor(share * 97) % i.samples.length] } : {}),
        });
      }
    }
    return out;
  }

  private advance(job: MockJob, now: number, dt: number): void {
    if (job.cancelRequestedAt !== null && now - job.cancelRequestedAt >= CANCEL_DELAY_MS) {
      this.cancelNow(job, now);
      return;
    }
    if (job.stage === 'preparing') {
      if (now - job.stageStartedAt < PREPARE_MS) return;
      for (const item of job.items) {
        this.closePhase(item, now, 'completed');
        this.line(job, now, 'info', `${this.itemLabel(item)}: conexión y destino comprobados`);
      }
      if (job.safety.enabled && job.safety.plans.length > 0) {
        job.stage = 'safety';
        job.stageStartedAt = now;
        for (const planId of job.safety.plans) {
          const active = this.world.runs.find((r) => r.planId === planId && (r.state === 'running' || r.state === 'queued' || r.state === 'retrying'));
          if (active) {
            job.safety.runIds.push(active.runId);
            this.line(job, now, 'info', `Copia previa: se une a la copia en curso de ${this.planName(planId)}`);
          } else {
            try {
              job.safety.runIds.push(this.engine.startRun(planId, 'manual', now, { fraction: 0.84, fail: false }));
              this.line(job, now, 'info', `Copia previa de ${this.planName(planId)} lanzada`);
            } catch (e) {
              this.line(job, now, 'error', `No se pudo lanzar la copia previa de ${this.planName(planId)}: ${e instanceof Error ? e.message : String(e)}`);
              this.failAll(job, now, 'La copia previa no se pudo hacer: no se ha tocado nada');
              return;
            }
          }
        }
        for (const item of job.items) {
          this.openPhase(item, 'safetyBackup', now);
          this.emitItem(job, item);
        }
      } else {
        this.startItems(job, now);
      }
      return;
    }
    if (job.stage === 'safety') {
      const runs = job.safety.runIds.map((id) => this.world.runs.find((r) => r.runId === id));
      if (runs.some((r) => !r || r.state === 'failed' || r.state === 'cancelled')) {
        this.line(job, now, 'error', 'La copia previa falló: no se ha tocado nada');
        this.failAll(job, now, 'La copia previa falló; no se ha tocado nada');
        return;
      }
      if (!runs.every((r) => r?.state === 'succeeded')) return;
      for (const r of runs) {
        if (!r?.versionId) continue;
        job.safety.versionIds.push(r.versionId);
        try {
          this.engine.pinVersion(r.versionId, true);
        } catch {
          // already protected or gone: the undo still lists it
        }
        this.line(job, now, 'info', `Copia previa guardada y protegida: ${this.versionFile(r.versionId)}`);
      }
      new ActivityLog(this.world).add({
        at: now,
        category: 'restore',
        level: 'info',
        ...this.firstServer(job),
        message: `Copia previa antes de restaurar: ${job.safety.versionIds.length} versión${job.safety.versionIds.length === 1 ? '' : 'es'} protegida${job.safety.versionIds.length === 1 ? '' : 's'}`,
      });
      for (const item of job.items) this.closePhase(item, now, 'completed');
      this.startItems(job, now);
      this.engine.invalidated.emit({ keys: [['versions'], ['restorePlan']] });
      return;
    }
    if (job.stage !== 'items') return;

    // Per target server, one item after the other; servers in parallel.
    const busy = new Set<string>();
    for (const item of job.items) {
      const key = item.serverId ?? 'local';
      if (item.dto.state === 'running') {
        busy.add(key);
        this.step(job, item, now, dt);
        if (item.dto.state === 'running') continue;
        busy.delete(key);
      }
    }
    for (const item of job.items) {
      const key = item.serverId ?? 'local';
      if (item.dto.state !== 'pending' || busy.has(key)) continue;
      busy.add(key);
      item.dto.state = 'running';
      this.openPhase(item, 'fetching', now);
      this.line(job, now, 'info', `${this.itemLabel(item)}: leyendo ${item.dto.versionFile} de ${platformWording('Este Mac')}`);
      this.emitItem(job, item);
      this.invalidate(job);
    }
    if (job.items.every((i) => i.dto.state !== 'pending' && i.dto.state !== 'running')) this.finish(job, now);
  }

  private startItems(job: MockJob, now: number): void {
    job.stage = 'items';
    job.stageStartedAt = now;
    for (const item of job.items) {
      item.dto.state = 'pending';
      delete item.dto.phase;
    }
    // The first item of each server starts in the next tick.
    this.advance(job, now, 0);
  }

  private step(job: MockJob, item: MockItem, now: number, dt: number): void {
    const t = (now - Date.parse(item.dto.phases[0]?.startedAt ?? iso(now))) / 1000;
    const variability = 1 + 0.2 * Math.sin(t / 1.7 + item.wobble) + (this.random() - 0.5) * 0.1;
    item.fraction = Math.min(1, item.fraction + (dt / item.durationMs) * Math.max(0.5, variability));
    // The simulation runs ~5× faster than a real restore; it reports a believable speed.
    const target = (item.bytesTotal / (item.durationMs / 1000)) * TIME_SCALE * variability * (item.dto.phase === 'verifying' ? 1.8 : 1);
    item.throughputBps += (target - item.throughputBps) * 0.35;
    if (item.failAt !== null && item.fraction >= item.failAt * 0.58 + 0.26) {
      this.failItem(job, item, now);
      return;
    }
    let acc = 0;
    let phase: RestorePhase = 'cleanup';
    for (const [p, share] of ITEM_PHASES) {
      acc += share;
      if (item.fraction < acc) {
        phase = p;
        break;
      }
    }
    if (phase !== item.dto.phase) {
      this.closePhase(item, now, 'completed');
      this.phaseLines(job, item, item.dto.phase, now);
      this.openPhase(item, phase, now);
      this.emitItem(job, item);
    }
    if (item.fraction >= 1) {
      this.closePhase(item, now, 'completed');
      this.phaseLines(job, item, 'cleanup', now);
      item.dto.state = 'succeeded';
      delete item.dto.phase;
      item.dto.restoredItems = item.restoredTotal;
      item.dto.restoredBytes = item.bytesTotal;
      item.dto.durationMs = now - Date.parse(item.dto.phases[0]?.startedAt ?? iso(now));
      if (item.createdDb && item.input.kind === 'database') this.createdOn(item.input.serverId).add(item.input.database);
      this.line(job, now, 'info', `${this.itemLabel(item)}: restaurado en ${formatDuration(item.dto.durationMs, 'es')}`);
      this.emitItem(job, item);
      this.invalidate(job);
    }
  }

  private phaseLines(job: MockJob, item: MockItem, phase: RestorePhase | undefined, now: number): void {
    const db = item.dto.kind === 'database';
    switch (phase) {
      case 'fetching':
        this.line(job, now, 'debug', `Staging: ~/Library/Caches/Arka/staging/${item.dto.id}`);
        break;
      case 'verifying':
        this.line(job, now, 'info', 'SHA-256 y CRC de las entradas correctos; sin rutas peligrosas en el zip');
        break;
      case 'restoring':
        if (db) {
          const t = item.input.kind === 'database' ? item.input : null;
          this.line(job, now, 'info', `Ejecutando el volcado sobre \`${t?.database ?? ''}\` (${t?.tables ? `${t.tables.length} tablas` : 'todas las tablas'})`);
          if (item.dto.warnings > 0) this.line(job, now, 'warn', 'DEFINER `admin`@`%` no existe en el destino: se quita de 2 rutinas');
        } else {
          this.line(job, now, 'info', `Escritos ${formatNumber(item.restoredTotal, 'es')} ficheros (temporal → rename atómico)`);
          if (item.dto.skipped > 0) this.line(job, now, 'info', `${formatNumber(item.dto.skipped, 'es')} ficheros ya existían y se han saltado`);
          if (item.dto.warnings > 0) this.line(job, now, 'warn', 'Enlace simbólico no restaurado: shop/public/storage');
        }
        break;
      case 'validating':
        this.line(job, now, 'info', db ? `Filas comprobadas: ${formatNumber(item.restoredTotal, 'es')} (coinciden con el manifiesto)` : 'Ficheros y bytes escritos coinciden con la versión');
        break;
      case 'cleanup':
        this.line(job, now, 'debug', 'Staging vaciado');
        break;
      default:
        break;
    }
  }

  private failItem(job: MockJob, item: MockItem, now: number): void {
    this.closePhase(item, now, 'failed');
    const message =
      item.dto.kind === 'database'
        ? 'ERROR 1142: el usuario `backup` no tiene permiso DROP en esta base de datos'
        : 'Permiso denegado al escribir shop/storage/logs/laravel.log';
    this.line(job, now, 'error', `${this.itemLabel(item)}: ${message}`);
    this.openPhase(item, 'cleanup', now + 1);
    this.closePhase(item, now + 240, 'completed');
    item.dto.state = 'failed';
    delete item.dto.phase;
    item.dto.error = { kind: 'permanent', code: 'restore_failed', message };
    item.dto.restoredItems = Math.round(item.restoredTotal * item.fraction * 0.8);
    item.dto.restoredBytes = Math.round(item.bytesTotal * item.fraction * 0.8);
    item.dto.durationMs = now - Date.parse(item.dto.phases[0]?.startedAt ?? iso(now));
    this.emitItem(job, item);
    this.invalidate(job);
  }

  private failAll(job: MockJob, now: number, message: string): void {
    for (const item of job.items) {
      this.closePhase(item, now, 'failed');
      item.dto.state = 'failed';
      delete item.dto.phase;
      item.dto.error = { kind: 'permanent', code: 'safety_backup_failed', message };
      this.emitItem(job, item);
    }
    this.finish(job, now);
  }

  private cancelNow(job: MockJob, now: number): void {
    for (const item of job.items) {
      if (item.dto.state === 'running') {
        this.closePhase(item, now, 'cancelled');
        this.openPhase(item, 'cleanup', now + 1);
        this.closePhase(item, now + 180, 'completed');
        item.dto.state = 'cancelled';
        delete item.dto.phase;
        item.dto.durationMs = now - Date.parse(item.dto.phases[0]?.startedAt ?? iso(now));
        this.line(job, now, 'warn', `${this.itemLabel(item)}: cancelado; limpiando`);
        this.emitItem(job, item);
      } else if (item.dto.state === 'pending') {
        item.dto.state = 'skipped';
        this.line(job, now, 'info', `${this.itemLabel(item)}: no llegó a empezar`);
        this.emitItem(job, item);
      }
    }
    job.state = 'cancelled';
    this.close(job, now);
  }

  private finish(job: MockJob, now: number): void {
    const ok = job.items.filter((i) => i.dto.state === 'succeeded').length;
    const failed = job.items.filter((i) => i.dto.state === 'failed').length;
    job.state = failed === 0 ? 'succeeded' : ok > 0 ? 'partiallySucceeded' : 'failed';
    this.close(job, now);
  }

  private close(job: MockJob, now: number): void {
    job.stage = 'done';
    job.finishedAt = now;
    const level = job.state === 'succeeded' ? 'info' : job.state === 'cancelled' || job.state === 'partiallySucceeded' ? 'warn' : 'error';
    const verdict: Record<RestoreState, string> = {
      queued: 'en cola',
      running: 'en curso',
      succeeded: 'completada',
      partiallySucceeded: 'completada en parte',
      failed: 'fallida',
      cancelled: 'cancelada',
    };
    this.line(job, now, level, `Restauración ${verdict[job.state]} en ${formatDuration(now - job.createdAt, 'es')}`);
    new ActivityLog(this.world).add({ at: now, category: 'restore', level, ...this.firstServer(job), message: `Restauración ${verdict[job.state]}: ${this.title(job)}` });
    this.state.emit({ restoreId: job.id, state: job.state });
    this.invalidate(job);
  }

  // =========================================================================
  // Helpers
  // =========================================================================

  private previewItem(input: RestoreItemInputDto, index: number): RestoreItemPreviewDto {
    const out: RestoreItemPreviewDto = { index, conflicts: 0, conflictSamples: [], writes: 0, bytes: 0, destructive: false };
    const problem = (key: string, details?: string) => ({ ...out, problemKey: key, ...(details ? { problemDetails: details } : {}) });
    const found = this.findVersion(input.versionId);
    if (!found) return problem('errors.notFound', `version '${input.versionId}' not found`);
    const { plan, version } = found;
    if (version.status !== 'available') return problem('errors.validation.versionNotRestorable', `the version is ${version.status}`);
    const t = input.target;
    const wantsDb = t.kind === 'database';
    if (wantsDb !== (version.kind === 'database')) return problem('errors.validation.incompatibleRestoreTarget');
    const destructive = t.kind === 'database' ? t.mode === 'replaceExisting' : t.conflict === 'overwrite';
    out.destructive = destructive;
    const resourcePlan = this.resourcePlanOf(t);
    if (destructive && resourcePlan) out.safetyPlanId = resourcePlan.resource.id;
    if (t.kind === 'database') {
      if (t.mode === 'replaceExisting' && t.confirmedName !== t.database) return problem('errors.validation.restoreNotConfirmed');
      const server = this.world.servers.find((s) => s.id === t.serverId);
      if (!server) return problem('errors.notFound', `server '${t.serverId}' not found`);
      if (!server.accessConfigs.some((a) => a.kind === (t.access ?? 'mysql'))) return problem('errors.validation.accessNotFound');
      if (server.health === 'offline') return problem('errors.connector', `${server.host}:3306: timeout tras 10 s`);
      const names = new Set([...listDatabases(server.id).map((d) => d.name), ...this.createdOn(server.id)]);
      out.databaseExists = names.has(t.database);
      const all = listTables(plan.resource.serverId, plan.source.kind === 'database' ? plan.source.database : '') ?? [];
      out.writes = t.tables && t.tables.length > 0 ? t.tables.length : all.length;
      const share = t.tables && t.tables.length > 0 ? all.filter((x) => t.tables?.includes(x.name)).reduce((s, x) => s + x.sizeBytes, 0) / Math.max(1, all.reduce((s, x) => s + x.sizeBytes, 0)) : 1;
      out.bytes = Math.round(version.originalSize * share);
      return out;
    }
    if (t.kind === 'serverFiles') {
      const server = this.world.servers.find((s) => s.id === t.serverId);
      if (!server) return problem('errors.notFound', `server '${t.serverId}' not found`);
      if (!server.accessConfigs.some((a) => a.kind === t.access)) return problem('errors.validation.accessNotFound');
      if (server.health === 'offline') return problem('errors.connector', `${server.host}:22: timeout tras 10 s`);
    }
    const root = t.kind === 'serverFiles' ? t.root : t.path;
    if (!root.startsWith('/')) return problem('errors.validation.invalidValue', 'the path must be absolute');
    const files = this.versionFiles(plan).filter((f) => inSubset(f.rel, t.subset));
    const scale = version.originalSize / Math.max(1, plan.resource.sizeBytes ?? version.originalSize);
    out.writes = files.length;
    out.bytes = Math.round(files.reduce((s, f) => s + f.bytes, 0) * scale);
    if (t.kind === 'serverFiles') {
      const existing = new Set(filesUnder(t.serverId, t.root).map((f) => f.rel));
      // A few files changed name since the version: not every one conflicts.
      const conflicts = files.filter((f) => existing.has(f.rel) && hashOf(f.rel) % 16 !== 0);
      out.conflicts = conflicts.length;
      out.conflictSamples = conflicts.slice(0, 20).map((f) => f.rel);
    }
    return out;
  }

  private makeItem(input: RestoreItemInputDto, preview: RestoreItemPreviewDto): MockItem {
    const found = this.findVersion(input.versionId);
    if (!found) throw new Error('version_not_found');
    const { plan, version } = found;
    const t = input.target;
    const resourcePlan = this.resourcePlanOf(t);
    const kind: ResourceKind = version.kind;
    let restoredTotal = preview.writes;
    let skipped = 0;
    if (t.kind === 'database') {
      const all = listTables(plan.resource.serverId, plan.source.kind === 'database' ? plan.source.database : '') ?? [];
      const chosen = t.tables && t.tables.length > 0 ? all.filter((x) => t.tables?.includes(x.name)) : all;
      restoredTotal = chosen.reduce((s, x) => s + (x.rows ?? 0), 0);
    } else if (t.conflict === 'skip') {
      skipped = preview.conflicts;
      restoredTotal = Math.max(0, preview.writes - preview.conflicts);
    }
    const bytesTotal = Math.max(1, preview.bytes);
    const throughput = kind === 'database' ? between(this.random, 26e6, 44e6) : between(this.random, 30e6, 60e6);
    const durationMs = Math.min(9_000, Math.max(4_500, (bytesTotal / throughput) * 1000 * 0.25));
    const server = 'serverId' in t ? this.world.servers.find((s) => s.id === t.serverId) : undefined;
    const target: RestoreTargetDto =
      t.kind === 'database'
        ? { kind: 'database', serverId: t.serverId, serverName: server?.name ?? '', access: t.access ?? 'mysql', database: t.database, mode: t.mode, ...(t.tables && t.tables.length > 0 ? { tables: t.tables } : {}) }
        : t.kind === 'localFolder'
          ? { kind: 'localFolder', path: t.path, conflict: t.conflict, subset: t.subset }
          : { kind: 'serverFiles', serverId: t.serverId, serverName: server?.name ?? '', access: t.access, root: t.root, conflict: t.conflict, subset: t.subset };
    const warnings = kind === 'database' ? (this.random() < 0.35 ? 2 : 0) : this.random() < 0.5 ? 1 : 0;
    const dto: RestoreItemDto = {
      id: `rsi-${hex(this.random, 10)}`,
      versionId: version.id,
      versionFile: version.file,
      versionCreatedAt: version.createdAt,
      kind,
      planId: plan.resource.id,
      planName: plan.name,
      target,
      ...(resourcePlan ? { resourcePlanId: resourcePlan.resource.id } : {}),
      state: 'pending',
      phases: [],
      warnings,
      restoredItems: 0,
      restoredBytes: 0,
      skipped,
    };
    return {
      dto,
      input: t,
      ...(server ? { serverId: server.id } : {}),
      bytesTotal,
      itemsTotal: kind === 'database' ? preview.writes : restoredTotal,
      restoredTotal,
      durationMs,
      fraction: 0,
      failAt: null,
      throughputBps: 0,
      wobble: this.random() * Math.PI * 2,
      samples: kind === 'database' ? plan.itemSamples : this.versionFiles(plan).slice(0, 40).map((f) => f.rel),
      createdDb: t.kind === 'database' && t.mode === 'createNew',
    };
  }

  /** The task whose resource a target writes into (copia previa, line "Restaurando"). */
  private resourcePlanOf(t: RestoreTargetInputDto): MockPlan | undefined {
    if (t.kind === 'database') {
      return this.world.plans.find((p) => p.resource.serverId === t.serverId && p.source.kind === 'database' && p.source.database === t.database);
    }
    if (t.kind === 'serverFiles') {
      return this.world.plans.find(
        (p) => p.resource.serverId === t.serverId && p.source.kind === 'files' && (overlaps(p.source.root, t.root)),
      );
    }
    return undefined;
  }

  private versionFiles(plan: MockPlan): { rel: string; bytes: number; mtime: number }[] {
    if (plan.source.kind !== 'files') return [];
    const { include, exclude } = plan.source;
    return filesUnder(plan.resource.serverId, plan.source.root).filter((f) => selectedByGlobs(f.rel, include, exclude));
  }

  private kindOf(input: RestoreItemInputDto): ResourceKind {
    return input.target.kind === 'database' ? 'database' : 'files';
  }

  private openPhase(item: MockItem, phase: RestorePhase, now: number): void {
    item.dto.phase = phase;
    item.dto.phases.push({ phase, startedAt: iso(now), bytes: 0, items: 0 });
  }

  private closePhase(item: MockItem, now: number, outcome: NonNullable<RestorePhaseRecordDto['outcome']>): void {
    const current = item.dto.phases.at(-1);
    if (!current || current.outcome) return;
    current.finishedAt = iso(Math.max(now, Date.parse(current.startedAt) + 1));
    current.outcome = outcome;
    current.bytes = current.phase === 'restoring' || current.phase === 'fetching' ? Math.round(item.bytesTotal * (outcome === 'completed' ? 1 : item.fraction)) : 0;
    current.items = current.phase === 'restoring' ? Math.round(item.restoredTotal * (outcome === 'completed' ? 1 : item.fraction)) : 0;
  }

  private emitItem(job: MockJob, item: MockItem): void {
    this.state.emit({
      restoreId: job.id,
      state: job.state,
      itemId: item.dto.id,
      itemState: item.dto.state,
      ...(item.dto.phase ? { phase: item.dto.phase } : {}),
      ...(item.serverId ? { serverId: item.serverId } : {}),
      ...(item.dto.resourcePlanId ? { planId: item.dto.resourcePlanId } : {}),
    });
  }

  private invalidate(job: MockJob): void {
    this.engine.invalidated.emit({ keys: [['schematic'], ['serverGroups'], ['restores'], ['restore', job.id], ['activity']] });
  }

  private line(job: MockJob, at: number, level: RunLogLineDto['level'], message: string): void {
    job.log.push({ ts: iso(at), level, message });
  }

  private summary(job: MockJob, now = Date.now()): RestoreSummaryDto {
    const servers = new Map<string, string>();
    for (const i of job.items) {
      const t = i.dto.target;
      if (t.kind !== 'localFolder') servers.set(t.serverId, t.serverName);
    }
    const end = job.finishedAt ?? now;
    return {
      id: job.id,
      createdAt: iso(job.createdAt),
      ...(job.startedAt !== undefined ? { startedAt: iso(job.startedAt) } : {}),
      ...(job.finishedAt !== undefined ? { finishedAt: iso(job.finishedAt) } : {}),
      ...(job.startedAt !== undefined ? { durationMs: Math.round(end - job.startedAt) } : {}),
      state: job.state,
      ...(job.pointInTime ? { pointInTime: job.pointInTime } : {}),
      servers: [...servers].map(([id, name]) => ({ id, name })),
      kinds: [...new Set(job.items.map((i) => i.dto.kind))],
      items: job.items.length,
      succeeded: job.items.filter((i) => i.dto.state === 'succeeded').length,
      failed: job.items.filter((i) => i.dto.state === 'failed').length,
      title: this.title(job),
      safetyVersionIds: [...job.safety.versionIds],
    };
  }

  private title(job: MockJob): string {
    return job.items.map((i) => (i.dto.kind === 'database' ? `BD ${i.input.kind === 'database' ? i.input.database : ''}` : `ficheros ${this.findPlan(i.dto.planId)?.resource.title ?? ''}`)).join(' + ');
  }

  private itemLabel(item: MockItem): string {
    return item.dto.kind === 'database' ? `BD ${item.input.kind === 'database' ? item.input.database : ''}` : `Ficheros ${this.findPlan(item.dto.planId)?.resource.title ?? ''}`;
  }

  private targetLabel(t: RestoreTargetDto): string {
    if (t.kind === 'database') return `${t.mode === 'replaceExisting' ? 'reemplazar' : 'crear'} \`${t.database}\` en ${t.serverName}`;
    if (t.kind === 'localFolder') return `carpeta ${t.path}`;
    return `${t.serverName}:${t.root}`;
  }

  private firstServer(job: MockJob): { serverId?: string } {
    const id = job.items.find((i) => i.serverId)?.serverId;
    return id ? { serverId: id } : {};
  }

  private createdOn(serverId: string): Set<string> {
    let set = this.created.get(serverId);
    if (!set) {
      set = new Set();
      this.created.set(serverId, set);
    }
    return set;
  }

  private planName(planId: string): string {
    return this.findPlan(planId)?.name ?? planId;
  }

  private versionFile(versionId: string): string {
    return this.findVersion(versionId)?.version.file ?? versionId;
  }

  private findPlan(planId: string): MockPlan | undefined {
    return this.world.plans.find((p) => p.resource.id === planId) ?? this.world.deletedPlans.find((p) => p.resource.id === planId);
  }

  private findVersion(versionId: string): { plan: MockPlan; version: VersionDto } | undefined {
    for (const plan of [...this.world.plans, ...this.world.deletedPlans]) {
      const version = plan.versions.find((v) => v.id === versionId);
      if (version) return { plan, version };
    }
    return undefined;
  }

  private version(versionId: string): { plan: MockPlan; version: VersionDto } {
    const found = this.findVersion(versionId);
    if (!found) throw new Error('version_not_found');
    return found;
  }

  private server(serverId: string): MockServer {
    const server = this.world.servers.find((s) => s.id === serverId);
    if (!server) throw new Error('server_not_found');
    return server;
  }

  private job(restoreId: string): MockJob {
    const job = this.jobs.find((j) => j.id === restoreId);
    if (!job) throw new Error('not_found');
    return job;
  }

  // =========================================================================
  // History (finished restores of the last weeks)
  // =========================================================================

  private seedHistory(now: number): void {
    const shop = this.world.plans.find((p) => p.resource.id === 'plan-shop');
    const www = this.world.plans.find((p) => p.resource.id === 'plan-www');
    const api = this.world.plans.find((p) => p.resource.id === 'plan-api');
    const media = this.world.plans.find((p) => p.resource.id === 'plan-media');
    const story: { ago: number; plans: MockPlan[]; outcome: 'ok' | 'partial' | 'cancelled' | 'failed'; mode: 'replace' | 'new' | 'local'; safety: boolean }[] = [];
    if (shop) story.push({ ago: 2 * HOUR + 14 * MINUTE, plans: [shop], outcome: 'ok', mode: 'new', safety: false });
    if (shop && www) story.push({ ago: 1 * DAY + 5 * HOUR, plans: [shop, www], outcome: 'ok', mode: 'replace', safety: true });
    if (media) story.push({ ago: 3 * DAY + 2 * HOUR, plans: [media], outcome: 'cancelled', mode: 'local', safety: false });
    if (api) story.push({ ago: 6 * DAY + 7 * HOUR, plans: [api], outcome: 'failed', mode: 'replace', safety: true });
    if (shop && www) story.push({ ago: 9 * DAY + 3 * HOUR, plans: [shop, www], outcome: 'partial', mode: 'replace', safety: true });
    if (www) story.push({ ago: 16 * DAY + 1 * HOUR, plans: [www], outcome: 'ok', mode: 'local', safety: false });
    for (const s of story) this.seedJob(now - s.ago, s.plans, s.outcome, s.mode, s.safety);
  }

  private seedJob(at: number, plans: MockPlan[], outcome: 'ok' | 'partial' | 'cancelled' | 'failed', mode: 'replace' | 'new' | 'local', safety: boolean): void {
    const random = this.random;
    const job: MockJob = {
      id: `rst-${hex(random, 10)}`,
      createdAt: at,
      startedAt: at,
      state: 'running',
      safety: { enabled: safety, runIds: [], versionIds: [], plans: [] },
      stage: 'done',
      stageStartedAt: at,
      items: [],
      log: [],
      cancelRequestedAt: null,
    };
    if (plans.length > 1) job.pointInTime = iso(at - 2 * HOUR);
    // Preparing and the safety backup run once for the whole job; then item after item.
    let cursor = at + 900 + (safety ? 24_000 : 0);
    let t = at;
    this.line(job, t, 'info', `Restauración ${job.id}: ${plans.length} elemento${plans.length === 1 ? '' : 's'}${safety ? ' · con copia previa' : ''}`);
    plans.forEach((plan, k) => {
      const version = plan.versions.find((v) => v.status !== 'deleted' && Date.parse(v.createdAt) < at) ?? plan.versions.at(-1);
      if (!version) return;
      const db = plan.source.kind === 'database';
      const server = this.world.servers.find((s) => s.id === plan.resource.serverId);
      const conflict: ConflictPolicy = mode === 'local' ? 'keepBoth' : 'overwrite';
      const input: RestoreTargetInputDto =
        plan.source.kind === 'database'
          ? { kind: 'database', serverId: plan.resource.serverId, access: 'mysql', database: mode === 'new' ? `${plan.source.database}_restaurada_${ymd(at)}` : plan.source.database, mode: mode === 'new' ? 'createNew' : 'replaceExisting', confirmedName: plan.source.database }
          : mode === 'local'
            ? { kind: 'localFolder', path: `/Users/ana/Desktop/Restaurado ${ymd(at)}`, conflict, subset: [] }
            : { kind: 'serverFiles', serverId: plan.resource.serverId, access: 'sftp', root: plan.source.root, conflict, subset: [] };
      const preview = this.previewItem({ versionId: version.id, target: input }, k);
      const item = this.makeItem({ versionId: version.id, target: input }, preview);
      if (!server && input.kind !== 'localFolder') return;
      const failHere = (outcome === 'partial' && k === plans.length - 1) || outcome === 'failed';
      const cancelHere = outcome === 'cancelled';
      const phases: RestorePhase[] = ['preparing', ...(safety ? (['safetyBackup'] as const) : []), 'fetching', 'verifying', 'restoring', 'validating', 'cleanup'];
      const total = item.durationMs * between(random, 1.4, 3.2);
      let state: RestoreItemState = 'succeeded';
      t = at;
      for (const phase of phases) {
        if (phase === 'fetching') t = Math.max(t, cursor);
        const d = phase === 'preparing' ? 900 : phase === 'safetyBackup' ? 24_000 : total * (ITEM_PHASES.find(([p]) => p === phase)?.[1] ?? 0.1);
        const failed = (failHere && phase === 'restoring') || (cancelHere && phase === 'restoring');
        item.dto.phases.push({
          phase,
          startedAt: iso(t),
          finishedAt: iso(t + (failed ? d * 0.6 : d)),
          bytes: phase === 'restoring' || phase === 'fetching' ? Math.round(item.bytesTotal * (failed ? 0.6 : 1)) : 0,
          items: phase === 'restoring' ? Math.round(item.restoredTotal * (failed ? 0.6 : 1)) : 0,
          outcome: failed ? (cancelHere ? 'cancelled' : 'failed') : 'completed',
        });
        t += failed ? d * 0.6 : d;
        this.phaseLines(job, item, phase, t);
        if (failed) {
          state = cancelHere ? 'cancelled' : 'failed';
          item.dto.phases.push({ phase: 'cleanup', startedAt: iso(t), finishedAt: iso(t + 300), bytes: 0, items: 0, outcome: 'completed' });
          t += 300;
          break;
        }
      }
      cursor = t;
      item.dto.state = state;
      item.fraction = state === 'succeeded' ? 1 : 0.6;
      item.dto.restoredItems = Math.round(item.restoredTotal * item.fraction);
      item.dto.restoredBytes = Math.round(item.bytesTotal * item.fraction);
      item.dto.durationMs = Math.round(t - Date.parse(item.dto.phases[0]?.startedAt ?? iso(t)));
      if (state === 'failed') {
        const message = db ? 'ERROR 2013: se perdió la conexión con el servidor MySQL durante la consulta' : 'Permiso denegado al escribir shop/storage/logs/laravel.log';
        item.dto.error = { kind: 'permanent', code: 'restore_failed', message };
        this.line(job, t, 'error', `${this.itemLabel(item)}: ${message}`);
      } else if (state === 'cancelled') {
        this.line(job, t, 'warn', `${this.itemLabel(item)}: cancelado; limpiando`);
      } else {
        this.line(job, t, 'info', `${this.itemLabel(item)}: restaurado en ${formatDuration(item.dto.durationMs, 'es')}`);
      }
      job.items.push(item);
    });
    if (job.items.length === 0) return;
    if (safety) {
      for (const item of job.items) {
        if (!item.dto.resourcePlanId) continue;
        const plan = this.findPlan(item.dto.resourcePlanId);
        const v = plan?.versions.find((x) => x.status === 'available' && Date.parse(x.createdAt) <= at);
        if (v) {
          job.safety.versionIds.push(v.id);
          this.line(job, at + 25_000, 'info', `Copia previa guardada y protegida: ${v.file}`);
        }
      }
    }
    const ok = job.items.filter((i) => i.dto.state === 'succeeded').length;
    const failed = job.items.filter((i) => i.dto.state === 'failed').length;
    job.state = outcome === 'cancelled' ? 'cancelled' : failed === 0 ? 'succeeded' : ok > 0 ? 'partiallySucceeded' : 'failed';
    job.finishedAt = t;
    job.log.sort((a, b) => (a.ts < b.ts ? -1 : a.ts > b.ts ? 1 : 0));
    this.jobs.push(job);
  }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

function ymd(ms: number): string {
  const d = new Date(ms);
  return `${d.getFullYear()}${String(d.getMonth() + 1).padStart(2, '0')}${String(d.getDate()).padStart(2, '0')}`;
}

function hashOf(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** The backend's `in_subset`: an entry is selected when it or one of its folders is listed. */
export function inSubset(rel: string, subset: readonly string[]): boolean {
  if (subset.length === 0) return true;
  const parts = rel.split('/');
  for (let i = 1; i <= parts.length; i++) if (subset.includes(parts.slice(0, i).join('/'))) return true;
  return false;
}

function norm(path: string): string {
  return path.replace(/\/+$/, '') || '/';
}

function overlaps(a: string, b: string): boolean {
  const x = norm(a);
  const y = norm(b);
  return x === y || x.startsWith(`${y === '/' ? '' : y}/`) || y.startsWith(`${x === '/' ? '' : x}/`);
}

/** Two items to the same place: the same database, or paths that overlap on one machine. */
/** Where a target writes: a database of a server, or a folder of a machine. */
function placeOf(t: RestoreItemInputDto['target'] | RestoreTargetDto): { machine: string; path: string } {
  if (t.kind === 'database') return { machine: `db:${t.serverId}`, path: `/${t.database}` };
  if (t.kind === 'localFolder') return { machine: 'local', path: t.path };
  return { machine: t.serverId, path: t.root };
}

function samePlace(a: { machine: string; path: string }, b: { machine: string; path: string }): boolean {
  return a.machine === b.machine && overlaps(a.path, b.path);
}

function overlapping(items: readonly RestoreItemInputDto[]): boolean {
  const places = items.map((i) => placeOf(i.target));
  for (let i = 0; i < places.length; i++) {
    for (let j = i + 1; j < places.length; j++) {
      const a = places[i];
      const b = places[j];
      if (a && b && samePlace(a, b)) return true;
    }
  }
  return false;
}
