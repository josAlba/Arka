/**
 * Live validation of each step of the restore wizard. Pure: the server data (lanes, servers)
 * and the preview of the backend come in through the context.
 */
import { normalizeRoot } from '@/features/tasks/model/paths';
import type { RestoreLaneDto, RestorePreviewDto, ServerDto } from '@/lib/contracts';
import { confirmNameOf, isSqliteLane, overwriteConfirmOf, resolution, STEPS, targetDatabase, type RestoreDraft, type StepId } from './draft';
import { isValidDbName, isValidSqlitePath } from './naming';

export type Issue =
  | 'noServer'
  | 'noResource'
  | 'noVersion'
  | 'dbName'
  | 'dbExists'
  | 'dbMissing'
  | 'noDbServer'
  | 'noTables'
  | 'path'
  | 'nothingSelected'
  | 'confirm'
  | 'problem'
  | 'previewPending';

export interface ValidationContext {
  lanes: readonly RestoreLaneDto[];
  servers: readonly ServerDto[];
  /** The preview of the current request (absent while loading). */
  preview?: RestorePreviewDto | undefined;
  /** The preview matches the current draft (not a placeholder of an older one). */
  previewFresh: boolean;
  now?: number;
}

/** A path the backend can write to: absolute (`/srv`, `C:\datos`), without `..`. */
export function isAbsolutePath(path: string): boolean {
  const p = normalizeRoot(path);
  return /^\/(?!.*(^|\/)\.\.(\/|$))/.test(p) && !p.includes('\0');
}

/** Problems of one step, the most important first. */
export function stepIssues(step: StepId, draft: RestoreDraft, ctx: ValidationContext): Issue[] {
  const out: Issue[] = [];
  const lanes = ctx.lanes.filter((l) => draft.planIds.includes(l.planId));
  switch (step) {
    case 'what':
      if (!draft.serverId) out.push('noServer');
      else if (lanes.length === 0) out.push('noResource');
      break;
    case 'when': {
      const res = resolution(draft, ctx.lanes, ctx.now);
      if (lanes.some((l) => !res.picked[l.planId])) out.push('noVersion');
      break;
    }
    case 'where':
      lanes.forEach((lane) => {
        const t = draft.targets[lane.planId];
        if (!t) return;
        const index = draft.planIds.indexOf(lane.planId);
        const p = ctx.previewFresh ? ctx.preview?.items[index] : undefined;
        if (t.kind === 'database') {
          const server = ctx.servers.find((s) => s.id === t.serverId);
          if (!server || !server.accesses.includes(lane.access)) out.push('noDbServer');
          if (t.mode === 'createNew' && !(isSqliteLane(lane) ? isValidSqlitePath(t.newName) : isValidDbName(targetDatabase(lane, t)))) out.push('dbName');
          if (!t.allTables && t.tables.length === 0) out.push('noTables');
          if (p?.databaseExists === true && t.mode === 'createNew') out.push('dbExists');
          if (p?.databaseExists === false && t.mode === 'replaceExisting') out.push('dbMissing');
        } else {
          if (t.where === 'otherPath' && !isAbsolutePath(t.otherPath)) out.push('path');
          if (t.where === 'local' && !isAbsolutePath(t.localPath)) out.push('path');
          if (t.selection.length === 0) out.push('nothingSelected');
        }
      });
      break;
    case 'safety':
      lanes.forEach((lane) => {
        const t = draft.targets[lane.planId];
        const typed = (draft.confirm[lane.planId] ?? '').trim();
        if (t?.kind === 'database' && t.mode === 'replaceExisting' && typed !== confirmNameOf(lane)) out.push('confirm');
        // Overwriting files on the server: its folder is typed, like a replaced database.
        const folder = t ? overwriteConfirmOf(lane, t) : undefined;
        if (folder !== undefined && typed !== folder) out.push('confirm');
      });
      break;
    case 'summary':
      if (!ctx.previewFresh || !ctx.preview) out.push('previewPending');
      else if (ctx.preview.problemKey || ctx.preview.items.some((i) => i.problemKey)) out.push('problem');
      break;
  }
  return [...new Set(out)];
}

/** The first step with a problem (the summary only blocks the final button). */
export function firstInvalidStep(draft: RestoreDraft, ctx: ValidationContext): StepId | undefined {
  return STEPS.find((s) => s !== 'summary' && stepIssues(s, draft, ctx).length > 0);
}
