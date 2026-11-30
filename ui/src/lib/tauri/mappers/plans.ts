/**
 * Tasks: `ScheduleInput`, `RetentionInput`, `SourceInput` and `OptionsInput` of
 * the backend ↔ `ScheduleDto`, `RetentionPolicyDto`, `SourceDto` and
 * `BackupOptionsDto` of the UI, plus `PlanDto` = `PlanSummaryDto` (`ListPlans`)
 * + `PlanDefinitionDto` (`GetPlan`) + the schematic resource (size and items).
 */
import type { HookInput, HooksInput } from '@/lib/contracts-daily';
import type {
  CreatePlan,
  OptionsInput,
  PlanDefinitionDto,
  PlanSummaryDto,
  ResourceNodeDto as BResourceNodeDto,
  RetentionInput,
  ScheduleInput,
  SourceInput,
  TargetInput,
  UpdatePlan,
} from '@/bindings';
import type {
  BackupOptionsDto,
  FileSelectionEditDto,
  PlanDto,
  PlanInputDto,
  PlanTargetDto,
  PlanUpdateDto,
  RetentionPolicyDto,
  ScheduleDto,
  SourceDto,
} from '@/lib/contracts';
import { dropNulls, some } from './common';

// --- Schedule ----------------------------------------------------------------------------

export function scheduleFromBackend(s: ScheduleInput): ScheduleDto {
  switch (s.type) {
    case 'manual':
      return { kind: 'manual' };
    case 'cron':
      return { kind: 'cron', expression: s.expr };
    case 'interval':
      return { kind: 'interval', everyMinutes: Math.max(1, Math.round(s.everySecs / 60)) };
    case 'whenConnected':
      return { kind: 'whenConnected', minIntervalHours: Math.max(1, Math.round((s.minIntervalSecs ?? 12 * 3600) / 3600)) };
  }
}

export function scheduleToBackend(s: ScheduleDto): ScheduleInput {
  switch (s.kind) {
    case 'manual':
      return { type: 'manual' };
    case 'cron':
      return { type: 'cron', expr: s.expression.trim() };
    case 'interval':
      return { type: 'interval', everySecs: Math.round(s.everyMinutes * 60) };
    case 'whenConnected':
      return { type: 'whenConnected', minIntervalSecs: Math.round(s.minIntervalHours * 3600) };
  }
}

// --- Retention ---------------------------------------------------------------------------

/** `minKeep` defaults to 1 when the backend leaves it to the settings. */
export function retentionFromBackend(r: RetentionInput): RetentionPolicyDto {
  return {
    ...some('keepLast', r.keepLast),
    ...some('keepWithinDays', r.keepWithinDays),
    ...some('gfs', r.gfs),
    ...some('maxTotalBytes', r.maxTotalBytes),
    minKeep: r.minKeep ?? 1,
  };
}

export function retentionToBackend(r: RetentionPolicyDto): RetentionInput {
  return {
    keepLast: r.keepLast ?? null,
    keepWithinDays: r.keepWithinDays ?? null,
    gfs: r.gfs ? { daily: r.gfs.daily, weekly: r.gfs.weekly, monthly: r.gfs.monthly, yearly: r.gfs.yearly } : null,
    maxTotalBytes: r.maxTotalBytes ?? null,
    minKeep: r.minKeep,
  };
}

/** Same policy (the backend fills absent rules with `null`). */
export function sameRetention(a: RetentionPolicyDto, b: RetentionPolicyDto): boolean {
  return JSON.stringify(retentionToBackend(a)) === JSON.stringify(retentionToBackend(b));
}

// --- Source ------------------------------------------------------------------------------

/** `tables: null` = every table (also the ones created later); `excludeData` = structure only. */
export function sourceFromBackend(s: SourceInput): SourceDto {
  if (s.kind === 'database') {
    const tables = s.tables ?? null;
    const container = s.container ?? null;
    const file = s.file ?? null;
    return {
      kind: 'database',
      access:
        s.access === 'postgres' || s.access === 'docker' || s.access === 'mongo' || s.access === 'redis' || s.access === 'local' || s.access === 'sftp'
          ? s.access
          : 'mysql',
      database: s.database,
      selection: { all: tables === null, tables: tables ?? [], structureOnly: s.excludeData ?? [] },
      // A database inside a container (RF-33).
      ...(container ? { container: { name: container.name, engine: container.engine, user: container.user } } : {}),
      // A SQLite database file (ADR-007).
      ...(file ? { file: { path: file.path, ...(file.volume ? { volume: { uuid: file.volume.uuid, relativeRoot: file.volume.relativeRoot, label: file.volume.label } } : {}) } } : {}),
    };
  }
  return {
    kind: 'files',
    access: s.access === 'sftp' || s.access === 'ftp' || s.access === 'docker' ? s.access : 'local',
    root: s.root,
    include: s.include ?? [],
    exclude: s.exclude ?? [],
    followSymlinks: s.followSymlinks ?? false,
    preserveMetadata: s.preserveMetadata ?? false,
    ...(s.volume ? { volume: { uuid: s.volume.uuid, relativeRoot: s.volume.relativeRoot, label: s.volume.label } } : {}),
    respectArkaignore: s.respectArkaignore ?? true,
    respectGitignore: s.respectGitignore ?? false,
    // A Docker volume (RF-58).
    ...(s.dockerVolume ? { dockerVolume: { name: s.dockerVolume.name, pauseContainers: s.dockerVolume.pauseContainers ?? false } } : {}),
  };
}

export function sourceToBackend(s: SourceDto): SourceInput {
  if (s.kind === 'database') {
    return {
      kind: 'database',
      access: s.access,
      database: s.database,
      tables: s.selection.all ? null : [...s.selection.tables],
      excludeData: [...s.selection.structureOnly],
      ...(s.container ? { container: { ...s.container } } : {}),
      ...(s.file ? { file: { path: s.file.path, ...(s.file.volume ? { volume: { ...s.file.volume } } : {}) } } : {}),
    };
  }
  return {
    kind: 'files',
    access: s.access,
    root: s.root,
    include: [...s.include],
    exclude: [...s.exclude],
    followSymlinks: s.followSymlinks,
    preserveMetadata: s.preserveMetadata,
    ...(s.volume ? { volume: { ...s.volume } } : {}),
    respectArkaignore: s.respectArkaignore ?? true,
    respectGitignore: s.respectGitignore ?? false,
    ...(s.dockerVolume ? { dockerVolume: { ...s.dockerVolume } } : {}),
  };
}

// --- Destinations of a task (SDD §6.3) ---------------------------------------------------

export function targetsFromBackend(targets: readonly TargetInput[] | null | undefined): PlanTargetDto[] {
  return (targets ?? []).map((t) => ({
    destinationId: t.destinationId,
    role: t.role,
    ...(t.retention ? { retention: retentionFromBackend(t.retention) } : {}),
  }));
}

export function targetsToBackend(targets: readonly PlanTargetDto[]): TargetInput[] {
  return targets.map((t) => ({
    destinationId: t.destinationId,
    role: t.role,
    retention: t.retention ? retentionToBackend(t.retention) : null,
  }));
}

/** Same destinations (order, roles and retentions). */
export function sameTargets(a: readonly PlanTargetDto[], b: readonly PlanTargetDto[]): boolean {
  return JSON.stringify(targetsToBackend(a)) === JSON.stringify(targetsToBackend(b));
}

// --- Options -----------------------------------------------------------------------------

/** Defaults of the backend: deflate 6, 2 retries; no run timeout = the UI maximum (24 h). */
export const BACKEND_DEFAULT_OPTIONS: BackupOptionsDto = { method: 'deflate', compressionLevel: 6, timeoutMinutes: 1_440, retries: 2 };

export function optionsFromBackend(o: OptionsInput): BackupOptionsDto {
  return {
    method: o.compression ?? BACKEND_DEFAULT_OPTIONS.method,
    compressionLevel: o.level ?? BACKEND_DEFAULT_OPTIONS.compressionLevel,
    timeoutMinutes: o.runTimeoutSecs != null ? Math.max(1, Math.round(o.runTimeoutSecs / 60)) : BACKEND_DEFAULT_OPTIONS.timeoutMinutes,
    retries: o.maxRetries ?? BACKEND_DEFAULT_OPTIONS.retries,
    ...(o.hooks ? { hooks: hooksFromBackend(o.hooks) } : {}),
    ...(o.conditions ? { conditions: { ...o.conditions, ssids: o.conditions.ssids ?? [] } } : {}),
    ...(o.format ? { format: o.format } : {}),
    ...(o.format === 'dedup' && o.fullReadEveryDays != null ? { fullReadEveryDays: o.fullReadEveryDays } : {}),
  };
}

/** Scripts as the UI keeps them (absent fields instead of `null`). */
function hooksFromBackend(h: NonNullable<OptionsInput['hooks']>): HooksInput {
  const one = (x: NonNullable<NonNullable<OptionsInput['hooks']>['before']>): HookInput => ({
    program: x.program,
    args: x.args ?? [],
    ...(x.timeoutSecs != null ? { timeoutSecs: x.timeoutSecs } : {}),
    onFailure: x.onFailure,
  });
  return { ...(h.before ? { before: one(h.before) } : {}), ...(h.after ? { after: one(h.after) } : {}) };
}

/**
 * `connectTimeout` is not in the form: `current` keeps it when editing. A task
 * without a run timeout shows the form's maximum; left there, it stays unlimited.
 */
export function optionsToBackend(o: BackupOptionsDto, current?: OptionsInput): OptionsInput {
  const unlimited = current !== undefined && current.runTimeoutSecs == null && o.timeoutMinutes === BACKEND_DEFAULT_OPTIONS.timeoutMinutes;
  return {
    compression: o.method,
    level: o.compressionLevel,
    connectTimeoutSecs: current?.connectTimeoutSecs ?? null,
    runTimeoutSecs: unlimited ? null : Math.round(o.timeoutMinutes * 60),
    maxRetries: o.retries,
    // Absent = no scripts and the general conditions (the backend reads both as "none").
    ...(o.hooks && {
      hooks: {
        before: o.hooks.before ? { ...o.hooks.before, timeoutSecs: o.hooks.before.timeoutSecs ?? null } : null,
        after: o.hooks.after ? { ...o.hooks.after, timeoutSecs: o.hooks.after.timeoutSecs ?? null } : null,
      },
    }),
    ...(o.conditions && { conditions: o.conditions }),
    // Absent mode: a zip when creating, the mode it had when editing (`UpdatePlan`).
    ...(o.format && { format: o.format }),
    ...(o.format === 'dedup' && o.fullReadEveryDays !== undefined && { fullReadEveryDays: o.fullReadEveryDays }),
  };
}

// --- Plans -------------------------------------------------------------------------------

/**
 * `PlanDto` of the Tasks screen and the wizard. `definition` defaults to the one `ListPlans`
 * already carries (`summary.definition`); `resource` adds size, items and max versions.
 */
export function planFromBackend(summary: PlanSummaryDto, definition: PlanDefinitionDto, resource?: BResourceNodeDto): PlanDto {
  const s = dropNulls(summary);
  return {
    id: s.id,
    name: s.name,
    serverId: s.serverId,
    serverName: s.serverName,
    ...some('groupId', s.serverGroupId),
    serverIdentity: s.serverIdentity,
    source: sourceFromBackend(definition.source),
    schedule: scheduleFromBackend(definition.schedule),
    retention: retentionFromBackend(definition.retention),
    options: optionsFromBackend(definition.options),
    enabled: s.enabled,
    lineState: s.lineState,
    ...some('activeRunId', s.activeRunId),
    ...some('lastRun', s.lastRun),
    ...some('nextRunAt', s.nextRunAt),
    ...some('sizeBytes', resource?.sizeBytes),
    ...some('itemCount', resource?.itemCount),
    versionsKept: s.versionsKept,
    ...some('versionsMax', resource?.versionsMax),
    storedBytes: s.storedBytes,
    // Older answers (and fixtures) have no targets: only Este Mac.
    ...((definition.targets ?? []).length > 0 ? { targets: targetsFromBackend(definition.targets) } : {}),
  };
}

/** `CreatePlan`. A paused task is created paused atomically (`enabled: false`). */
export function createPlanToBackend(input: PlanInputDto): CreatePlan {
  return {
    enabled: input.enabled,
    serverId: input.serverId,
    name: input.name.trim(),
    source: sourceToBackend(input.source),
    schedule: scheduleToBackend(input.schedule),
    misfire: null,
    retention: retentionToBackend(input.retention),
    options: optionsToBackend(input.options),
  };
}

/** What saving an edited task takes: `UpdatePlan`, `ChangeRetention` and `EnablePlan`/`DisablePlan`. */
export interface PlanEdit {
  /** `null`: name, schedule and options did not change. */
  update: UpdatePlan | null;
  /** `null`: same retention. */
  retention: RetentionInput | null;
  /** `null`: same state. */
  enabled: boolean | null;
}

/** Diff between the stored definition and the form: only what changed is sent. */
/**
 * The whole source of a files task with a new selection (SDD §6.3.2), or `null` if nothing
 * changed. Everything else (folder, volume, Docker volume, flags) is kept as stored.
 */
export function fileSelectionToBackend(current: SourceInput, edit: FileSelectionEditDto | undefined): SourceInput | null {
  if (!edit || current.kind !== 'files') return null;
  const before = sourceFromBackend(current);
  if (before.kind !== 'files') return null;
  const after: SourceDto = {
    ...before,
    include: edit.include.filter((g) => g.trim() !== ''),
    exclude: edit.exclude.filter((g) => g.trim() !== ''),
    respectArkaignore: edit.respectArkaignore,
    respectGitignore: edit.respectGitignore,
  };
  const next = sourceToBackend(after);
  return JSON.stringify(next) === JSON.stringify(sourceToBackend(before)) ? null : next;
}

export function planEditToBackend(current: PlanDefinitionDto, next: PlanUpdateDto): PlanEdit {
  const name = next.name.trim();
  const schedule = scheduleToBackend(next.schedule);
  const options = optionsToBackend(next.options, current.options);
  // Both sides through the same mapper: same key order.
  const sameSchedule = JSON.stringify(schedule) === JSON.stringify(scheduleToBackend(scheduleFromBackend(current.schedule)));
  const sameOptions = JSON.stringify(optionsFromBackend(options)) === JSON.stringify(optionsFromBackend(current.options));
  const source = fileSelectionToBackend(current.source, next.fileSelection);
  const update: UpdatePlan | null =
    name === current.name && sameSchedule && sameOptions && !source
      ? null
      : {
          planId: current.id,
          ...(name !== current.name ? { name } : {}),
          ...(sameSchedule ? {} : { schedule }),
          ...(sameOptions ? {} : { options }),
          ...(source ? { source } : {}),
        };
  const retention = sameRetention(next.retention, retentionFromBackend(current.retention)) ? null : retentionToBackend(next.retention);
  return { update, retention, enabled: next.enabled === current.enabled ? null : next.enabled };
}
