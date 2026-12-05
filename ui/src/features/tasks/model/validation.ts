/**
 * Per-step validation of the task wizard. Pure: each function returns the list
 * of issues (i18n keys under `tasks.wizard.issues`) — empty means "can go on".
 * The backend validates again; this only gives instant feedback.
 */
import type { AccessKind, PlanDto } from '@/lib/contracts';
import { validateGlob } from '@/lib/mock/glob';
import { validateRetention } from '@/lib/retention-format';
import { draftToSchedule, validateSchedule } from '@/lib/schedule';
import { draftAccess, type StepId, type WizardDraft } from './draft';
import { isAbsolutePath } from './paths';

export type WizardIssue =
  | 'serverRequired'
  | 'kindUnavailable'
  | 'databaseRequired'
  | 'sqlitePathRequired'
  | 'noTables'
  | 'rootRequired'
  | 'rootRelative'
  | 'badGlob'
  | 'noFiles'
  | 'noDays'
  | 'cronFields'
  | 'cronSyntax'
  | 'cronRange'
  | 'tooFrequent'
  | 'never'
  | 'keepLast'
  | 'keepWithin'
  | 'gfs'
  | 'maxTotal'
  | 'minKeep'
  | 'nameRequired'
  | 'nameTaken'
  | 'compression'
  | 'timeout'
  | 'retries'
  | 'whenConnectedNeedsVolume'
  | 'targetsPrimary'
  | 'targetsDuplicate'
  | 'targetsRetention'
  | 'sourceVolumeIsDestination'
  /** A Docker volume source without a volume chosen (RF-58). */
  | 'volumeRequired';

export interface ValidationContext {
  /** Accesses of the selected server. */
  accesses: readonly AccessKind[];
  /** Existing tasks (name uniqueness per server). */
  plans: readonly Pick<PlanDto, 'id' | 'name' | 'serverId'>[];
  /** Task being edited (excluded from the uniqueness check). */
  planId?: string;
  /** Files the current globs select (from `PreviewFileSelection`), when known. */
  selectedFiles?: number;
  /** The volume of each destination (the source volume cannot be one of them). */
  destinationVolumes?: Readonly<Record<string, string | undefined>>;
  now: number;
}

/** The include/exclude globs of the draft that are malformed (named in the `badGlob` message). */
export function invalidGlobs(draft: WizardDraft): string[] {
  return [...draft.include, ...draft.exclude].filter((g) => validateGlob(g) !== null);
}

export function validateServerStep(draft: WizardDraft): WizardIssue[] {
  return draft.serverId ? [] : ['serverRequired'];
}

export function validateResourceStep(draft: WizardDraft, ctx: Pick<ValidationContext, 'accesses' | 'selectedFiles'>): WizardIssue[] {
  if (!draftAccess(draft, ctx.accesses)) return ['kindUnavailable'];
  if (draft.dockerVolume) {
    if (!draft.dockerVolume.name) return ['volumeRequired'];
    return [...draft.include, ...draft.exclude].some((g) => validateGlob(g) !== null) ? ['badGlob'] : [];
  }
  if (draft.kind === 'database' && draft.sqlite) {
    const path = draft.sqlitePath.trim();
    if (!path) return ['sqlitePathRequired'];
    if (!isAbsolutePath(path)) return ['rootRelative'];
    if (!draft.allTables && draft.tables.length === 0) return ['noTables'];
    return [];
  }
  if (draft.kind === 'database') {
    if (!draft.database) return ['databaseRequired'];
    if (!draft.allTables && draft.tables.length === 0) return ['noTables'];
    return [];
  }
  const issues: WizardIssue[] = [];
  const root = draft.root.trim();
  if (!root) issues.push('rootRequired');
  else if (!isAbsolutePath(root)) issues.push('rootRelative');
  if ([...draft.include, ...draft.exclude].some((g) => validateGlob(g) !== null)) issues.push('badGlob');
  if (root && ctx.selectedFiles === 0) issues.push('noFiles');
  return issues;
}

export function validateScheduleStep(draft: WizardDraft, now: number): WizardIssue[] {
  if (draft.schedule.mode === 'weekly' && draft.schedule.days.length === 0) return ['noDays'];
  if (draft.schedule.mode === 'whenConnected' && !draft.volume) return ['whenConnectedNeedsVolume'];
  const issue = validateSchedule(draftToSchedule(draft.schedule), now);
  if (issue === null) return [];
  const map: Record<NonNullable<typeof issue>, WizardIssue> = {
    fields: 'cronFields',
    syntax: 'cronSyntax',
    range: 'cronRange',
    tooFrequent: 'tooFrequent',
    noDays: 'noDays',
    never: 'never',
  };
  return [map[issue]];
}

export function validateRetentionStep(draft: WizardDraft): WizardIssue[] {
  return validateRetention(draft.retention);
}

export function validateDestinationsStep(draft: WizardDraft, ctx: Pick<ValidationContext, 'destinationVolumes'>): WizardIssue[] {
  const issues: WizardIssue[] = [];
  const t = draft.targets;
  if (t.filter((x) => x.role === 'primary').length !== 1) issues.push('targetsPrimary');
  if (new Set(t.map((x) => x.destinationId)).size !== t.length) issues.push('targetsDuplicate');
  if (t.some((x) => x.retention && validateRetention(x.retention).length > 0)) issues.push('targetsRetention');
  const source = draft.volume?.uuid;
  if (source && t.some((x) => ctx.destinationVolumes?.[x.destinationId] === source)) issues.push('sourceVolumeIsDestination');
  return issues;
}

export function validateOptionsStep(draft: WizardDraft, ctx: Pick<ValidationContext, 'plans' | 'planId'>): WizardIssue[] {
  const issues: WizardIssue[] = [];
  const name = draft.name.trim();
  if (!name) issues.push('nameRequired');
  else if (
    ctx.plans.some((p) => p.serverId === draft.serverId && p.id !== ctx.planId && p.name.trim().toLowerCase() === name.toLowerCase())
  ) {
    issues.push('nameTaken');
  }
  const o = draft.options;
  if (!Number.isInteger(o.compressionLevel) || o.compressionLevel < 0 || o.compressionLevel > 9) issues.push('compression');
  if (!Number.isInteger(o.timeoutMinutes) || o.timeoutMinutes < 1 || o.timeoutMinutes > 1440) issues.push('timeout');
  if (!Number.isInteger(o.retries) || o.retries < 0 || o.retries > 5) issues.push('retries');
  return issues;
}

/** Issues of one step. The summary step aggregates every other step. */
export function stepIssues(step: StepId, draft: WizardDraft, ctx: ValidationContext): WizardIssue[] {
  switch (step) {
    case 'server':
      return validateServerStep(draft);
    case 'resource':
      return validateResourceStep(draft, ctx);
    case 'schedule':
      return validateScheduleStep(draft, ctx.now);
    case 'retention':
      return validateRetentionStep(draft);
    case 'destinations':
      return validateDestinationsStep(draft, ctx);
    case 'options':
      return validateOptionsStep(draft, ctx);
    case 'summary':
      return [
        ...validateServerStep(draft),
        ...validateResourceStep(draft, ctx),
        ...validateScheduleStep(draft, ctx.now),
        ...validateRetentionStep(draft),
        ...validateDestinationsStep(draft, ctx),
        ...validateOptionsStep(draft, ctx),
      ];
  }
}

/** First step with issues (where "Crear" sends the user back to), or null. */
export function firstInvalidStep(draft: WizardDraft, ctx: ValidationContext): StepId | null {
  const order: StepId[] = ['server', 'resource', 'schedule', 'retention', 'destinations', 'options'];
  return order.find((s) => stepIssues(s, draft, ctx).length > 0) ?? null;
}
