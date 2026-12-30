/**
 * State of the restore wizard (SDD §14.9) and how it becomes a request. Pure.
 *
 * One lane = one resource (task) of the server. The user picks the lanes ("Qué"), an instant
 * with the cursor or a pinned version per lane ("Cuándo") and a target per lane ("Dónde").
 */
import type {
  AccessKind,
  ConflictPolicy,
  DbRestoreMode,
  RestoreItemInputDto,
  RestoreLaneDto,
  RestoreVersionPointDto,
  ServerDto,
} from '@/lib/contracts';
import { normalizeRoot } from '@/features/tasks/model/paths';
import { resolveAt, type Resolution } from '@/lib/restore-resolver';
import { fileName, proposedDbName, proposedSqlitePath } from './naming';
import { selectionToSubset, ROOT } from './selection';

export const STEPS = ['what', 'when', 'where', 'safety', 'summary'] as const;
export type StepId = (typeof STEPS)[number];

export interface DbTargetDraft {
  kind: 'database';
  mode: DbRestoreMode;
  /** Target server (the original one by default). */
  serverId: string;
  /** "Crear una BD nueva": the name (proposed until the user types one). */
  newName: string;
  nameTouched: boolean;
  allTables: boolean;
  tables: string[];
}

export type FilesWhere = 'original' | 'otherPath' | 'local';

export interface FilesTargetDraft {
  kind: 'files';
  where: FilesWhere;
  otherPath: string;
  localPath: string;
  conflict: ConflictPolicy;
  /** Selected entries of the version (relative paths; `ROOT` = everything). */
  selection: string[];
}

export type TargetDraft = DbTargetDraft | FilesTargetDraft;

export interface RestoreDraft {
  serverId: string | null;
  /** Lanes to restore. */
  planIds: string[];
  /** Instant of the cursor (ms); null = now. */
  at: number | null;
  /** Lanes whose version was fixed with a click (planId → versionId). */
  pins: Record<string, string>;
  targets: Record<string, TargetDraft>;
  safetyBackup: boolean;
  /** "Escribe su nombre": what the user typed per replaced database (planId → text). */
  confirm: Record<string, string>;
}

/** How the wizard opens: from the navigation, a resource, a server, a version or "Deshacer". */
export interface RestorePreset {
  serverId?: string;
  planIds?: string[];
  /** Exact versions (a version of the registry, the safety backup of a restore). */
  versionIds?: string[];
  at?: number;
  /** "Deshacer": the targets replace the originals (the copies are of them). */
  undo?: boolean;
  /** Only these entries of the files lanes (relative paths; "Versiones en las copias"). */
  selection?: string[];
}

export function emptyDraft(): RestoreDraft {
  return { serverId: null, planIds: [], at: null, pins: {}, targets: {}, safetyBackup: true, confirm: {} };
}

/** A lane of a SQLite file (ADR-007): a database read through `local` or `sftp`. */
export function isSqliteLane(lane: Pick<RestoreLaneDto, 'kind' | 'access'>): boolean {
  return lane.kind === 'database' && (lane.access === 'local' || lane.access === 'sftp');
}

/** What the user types to replace a database: its name, or the name of a SQLite file. */
export function confirmNameOf(lane: Pick<RestoreLaneDto, 'kind' | 'access' | 'title'>): string {
  return isSqliteLane(lane) ? fileName(lane.title) : lane.title;
}

export function defaultTarget(
  lane: Pick<RestoreLaneDto, 'kind' | 'title'> & Partial<Pick<RestoreLaneDto, 'access'>>,
  serverId: string,
  version: Pick<RestoreVersionPointDto, 'createdAt'> | undefined,
): TargetDraft {
  // Redis (RF-57): a guided restore that overwrites nothing (the RDB goes next to the live one).
  if (lane.kind === 'database' && lane.access === 'redis') {
    return { kind: 'database', mode: 'createNew', serverId, newName: lane.title, nameTouched: true, allTables: true, tables: [] };
  }
  // Safe by default (nothing existing is replaced): a new database next to the current one,
  // and files that never overwrite what is already there. Replacing is an explicit choice.
  if (lane.kind === 'database') {
    const createdAt = version?.createdAt ?? new Date().toISOString();
    return {
      kind: 'database',
      mode: 'createNew',
      serverId,
      newName: lane.access && isSqliteLane({ kind: lane.kind, access: lane.access }) ? proposedSqlitePath(lane.title, createdAt) : proposedDbName(lane.title, createdAt),
      nameTouched: false,
      allTables: true,
      tables: [],
    };
  }
  return { kind: 'files', where: 'original', otherPath: '', localPath: '', conflict: 'skip', selection: [ROOT] };
}

/** "Deshacer": the safety backup goes back over what the restore changed. */
function undoTarget(target: TargetDraft): TargetDraft {
  return target.kind === 'database' ? { ...target, mode: 'replaceExisting' } : { ...target, where: 'original', conflict: 'overwrite' };
}

/** The draft a preset opens with, once the lanes of its server are known. */
export function draftFromPreset(preset: RestorePreset, lanes: readonly RestoreLaneDto[] | undefined): RestoreDraft {
  const draft = emptyDraft();
  if (!preset.serverId) return draft;
  draft.serverId = preset.serverId;
  if (preset.at !== undefined) draft.at = preset.at;
  if (!lanes) return draft;
  const byVersion = new Map<string, RestoreLaneDto>();
  for (const lane of lanes) for (const v of lane.versions) byVersion.set(v.id, lane);
  for (const versionId of preset.versionIds ?? []) {
    const lane = byVersion.get(versionId);
    if (!lane) continue;
    if (!draft.planIds.includes(lane.planId)) draft.planIds.push(lane.planId);
    draft.pins[lane.planId] = versionId;
  }
  for (const planId of preset.planIds ?? []) if (lanes.some((l) => l.planId === planId) && !draft.planIds.includes(planId)) draft.planIds.push(planId);
  draft.planIds = orderPlans(draft.planIds, lanes);
  const ready = withTargets(draft, lanes);
  if (preset.undo) {
    for (const [planId, target] of Object.entries(ready.targets)) ready.targets[planId] = undoTarget(target);
  }
  if (preset.selection && preset.selection.length > 0) {
    for (const [planId, target] of Object.entries(ready.targets)) {
      if (target.kind === 'files') ready.targets[planId] = { ...target, selection: [...preset.selection] };
    }
  }
  return ready;
}

/** Database lanes first (they run first on a server), then in lane order. */
export function orderPlans(planIds: readonly string[], lanes: readonly RestoreLaneDto[]): string[] {
  const index = (id: string) => lanes.findIndex((l) => l.planId === id);
  return [...planIds].sort((a, b) => index(a) - index(b));
}

/** Adds a default target to every chosen lane that has none (and drops the others). */
export function withTargets(draft: RestoreDraft, lanes: readonly RestoreLaneDto[]): RestoreDraft {
  const res = resolution(draft, lanes);
  const targets: Record<string, TargetDraft> = {};
  for (const planId of draft.planIds) {
    const lane = lanes.find((l) => l.planId === planId);
    if (!lane || !draft.serverId) continue;
    targets[planId] = draft.targets[planId] ?? defaultTarget(lane, draft.serverId, res.picked[planId]);
  }
  return { ...draft, targets };
}

/** The version of each chosen lane (cursor or pin). */
export function resolution(draft: Pick<RestoreDraft, 'at' | 'pins' | 'planIds'>, lanes: readonly RestoreLaneDto[], now = Date.now()): Resolution<RestoreVersionPointDto> {
  return resolveAt(
    lanes.filter((l) => draft.planIds.includes(l.planId)),
    draft.at ?? now,
    draft.pins,
  );
}

// ---------------------------------------------------------------------------
// Reducer
// ---------------------------------------------------------------------------

export type DraftAction =
  | { type: 'server'; serverId: string; lanes: readonly RestoreLaneDto[] }
  | { type: 'plans'; planIds: string[]; lanes: readonly RestoreLaneDto[] }
  | { type: 'at'; at: number | null }
  | { type: 'pin'; planId: string; versionId: string | null }
  | { type: 'target'; planId: string; target: TargetDraft }
  | { type: 'safety'; on: boolean }
  | { type: 'confirm'; planId: string; text: string }
  | { type: 'reset'; draft: RestoreDraft };

export function reduce(draft: RestoreDraft, action: DraftAction): RestoreDraft {
  switch (action.type) {
    case 'server': {
      if (action.serverId === draft.serverId) return draft;
      // A new server: every resource is chosen (the "Ambos" card) until the user narrows it.
      const next: RestoreDraft = { ...emptyDraft(), serverId: action.serverId, safetyBackup: draft.safetyBackup, planIds: action.lanes.map((l) => l.planId) };
      return withTargets(next, action.lanes);
    }
    case 'plans':
      return withTargets({ ...draft, planIds: orderPlans(action.planIds, action.lanes) }, action.lanes);
    case 'at':
      return { ...draft, at: action.at };
    case 'pin': {
      const pins = { ...draft.pins };
      if (action.versionId) pins[action.planId] = action.versionId;
      else delete pins[action.planId];
      return { ...draft, pins };
    }
    case 'target':
      return { ...draft, targets: { ...draft.targets, [action.planId]: action.target } };
    case 'safety':
      return { ...draft, safetyBackup: action.on };
    case 'confirm':
      return { ...draft, confirm: { ...draft.confirm, [action.planId]: action.text } };
    case 'reset':
      return action.draft;
  }
}

// ---------------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------------

/** The database access of a server that can receive a dump of `engine` (MySQL ↔ MariaDB). */
export function dbAccessOf(server: Pick<ServerDto, 'accesses'> | undefined, engine: AccessKind): AccessKind | undefined {
  if (!server) return undefined;
  if (server.accesses.includes(engine)) return engine;
  return undefined;
}

/** Name of the database a target writes into (the file name of a SQLite target). */
export function targetDatabase(lane: Pick<RestoreLaneDto, 'title'> & Partial<Pick<RestoreLaneDto, 'kind' | 'access'>>, t: DbTargetDraft): string {
  const file = targetFile(lane, t);
  if (file !== undefined) return fileName(file);
  return t.mode === 'replaceExisting' ? lane.title : t.newName.trim();
}

/** The SQLite file a target writes (`undefined` for a database server). */
export function targetFile(lane: Pick<RestoreLaneDto, 'title'> & Partial<Pick<RestoreLaneDto, 'kind' | 'access'>>, t: DbTargetDraft): string | undefined {
  if (!lane.kind || !lane.access || !isSqliteLane({ kind: lane.kind, access: lane.access })) return undefined;
  return t.mode === 'replaceExisting' ? lane.title : t.newName.trim();
}

/**
 * The items of the request. `confirmed`: what to send as `confirmedName` — the typed text
 * (start) or the name itself (previews before the step "Seguridad", which only look for the
 * other problems: the confirmation is checked on the client until then).
 */
export function draftToItems(
  draft: RestoreDraft,
  lanes: readonly RestoreLaneDto[],
  confirmed: 'typed' | 'assume',
  now = Date.now(),
): RestoreItemInputDto[] {
  const res = resolution(draft, lanes, now);
  const out: RestoreItemInputDto[] = [];
  for (const planId of draft.planIds) {
    const lane = lanes.find((l) => l.planId === planId);
    const version = res.picked[planId];
    const target = draft.targets[planId];
    if (!lane || !version || !target || !draft.serverId) continue;
    if (target.kind === 'database') {
      const database = targetDatabase(lane, target);
      out.push({
        versionId: version.id,
        target: {
          kind: 'database',
          serverId: target.serverId,
          access: lane.access,
          database,
          mode: target.mode,
          ...(target.mode === 'replaceExisting' ? { confirmedName: confirmed === 'typed' ? (draft.confirm[planId] ?? '') : database } : {}),
          ...(!target.allTables ? { tables: [...target.tables] } : {}),
          ...(targetFile(lane, target) !== undefined ? { file: targetFile(lane, target) } : {}),
        },
      });
    } else {
      const subset = selectionToSubset(target.selection);
      out.push({
        versionId: version.id,
        target:
          target.where === 'local'
            ? { kind: 'localFolder', path: normalizeRoot(target.localPath), conflict: target.conflict, subset }
            : {
                kind: 'serverFiles',
                serverId: draft.serverId,
                access: lane.access,
                root: target.where === 'original' ? originalRoot(lane) : target.otherPath.trim(),
                conflict: target.conflict,
                subset,
              },
      });
    }
  }
  return out;
}

/** Where the files of a lane were read: its root, or the folder of a Docker volume (RF-58). */
export function originalRoot(lane: Pick<RestoreLaneDto, 'access' | 'title'>): string {
  return lane.access === 'docker' ? `/var/lib/docker/volumes/${lane.title}/_data` : lane.title;
}

/** The folder of the server that a files target writes into (`undefined` for this computer). */
export function serverRoot(lane: Pick<RestoreLaneDto, 'access' | 'title'>, t: FilesTargetDraft): string | undefined {
  if (t.where === 'local') return undefined;
  return t.where === 'original' ? originalRoot(lane) : t.otherPath.trim();
}

/**
 * The folder the user types to overwrite files on the server (like the name of a replaced
 * database); `undefined` when the target overwrites nothing there.
 */
export function overwriteConfirmOf(lane: Pick<RestoreLaneDto, 'access' | 'title'>, t: TargetDraft): string | undefined {
  if (t.kind !== 'files' || t.conflict !== 'overwrite') return undefined;
  return serverRoot(lane, t);
}

/** Whether something is replaced or overwritten ("Restaurar" in red, copia previa by default). */
export function isDestructive(target: TargetDraft): boolean {
  return target.kind === 'database' ? target.mode === 'replaceExisting' : target.conflict === 'overwrite';
}
