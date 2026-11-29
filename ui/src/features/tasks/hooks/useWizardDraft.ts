/**
 * State of the task wizard: the draft (reducer), the current step with its
 * direction (for the slide), and whether anything changed (discard prompt).
 */
import { useCallback, useReducer } from 'react';
import type { AccessKind, BackupOptionsDto, DockerVolumeSourceDto, PlanTargetDto, ResourceKind, RetentionPolicyDto, VolumeRefDto } from '@/lib/contracts';
import type { HooksInput, RunConditionsInput } from '@/lib/contracts-daily';
import type { ScheduleDraft } from '@/lib/schedule';
import { fileNameOf, STEPS, type StepId, type WizardDraft } from '../model/draft';

export type DraftAction =
  | { type: 'server'; serverId: string }
  | { type: 'kind'; kind: ResourceKind }
  | { type: 'database'; database: string }
  /** A SQLite file instead of a database server (ADR-007). */
  | { type: 'sqlite'; on: boolean }
  /** The path of the SQLite file (its name becomes the database). */
  | { type: 'sqlitePath'; path: string }
  | { type: 'tables'; database: string; all: boolean; tables: string[] }
  | { type: 'structureOnly'; table: string; on: boolean }
  | { type: 'root'; root: string }
  | { type: 'globs'; include?: string[]; exclude?: string[] }
  | { type: 'files'; followSymlinks?: boolean; preserveMetadata?: boolean; respectArkaignore?: boolean; respectGitignore?: boolean }
  | { type: 'schedule'; schedule: ScheduleDraft }
  | { type: 'retention'; retention: RetentionPolicyDto }
  | { type: 'options'; options: Partial<BackupOptionsDto> }
  | { type: 'targets'; targets: PlanTargetDto[] }
  | { type: 'volume'; volume: VolumeRefDto | null }
  /** The database engine of a server with several (MySQL, MongoDB, Redis…). */
  | { type: 'dbAccess'; access: AccessKind }
  /** A Docker volume as the source (RF-58); `null`: a folder again. */
  | { type: 'dockerVolume'; volume: DockerVolumeSourceDto | null }
  /** Scripts before and after (empty: none). */
  | { type: 'hooks'; hooks: HooksInput }
  /** Own run conditions (`null`: the general ones). */
  | { type: 'conditions'; conditions: RunConditionsInput | null }
  | { type: 'name'; name: string; touched?: boolean }
  | { type: 'enabled'; enabled: boolean };

export function draftReducer(draft: WizardDraft, action: DraftAction): WizardDraft {
  switch (action.type) {
    case 'server':
      if (draft.serverId === action.serverId) return draft;
      // Another server: the resource chosen on the previous one no longer applies.
      return {
        ...draft,
        serverId: action.serverId,
        database: null,
        sqlitePath: '',
        allTables: true,
        tables: [],
        structureOnly: [],
        root: '',
        volume: null,
        dockerVolume: null,
        dbAccess: null,
      };
    case 'kind':
      return { ...draft, kind: action.kind, dockerVolume: action.kind === 'database' ? null : draft.dockerVolume };
    case 'sqlite':
      if (draft.sqlite === action.on) return draft;
      return { ...draft, sqlite: action.on, database: null, sqlitePath: '', allTables: true, tables: [], structureOnly: [], volume: null };
    case 'sqlitePath': {
      const name = fileNameOf(action.path);
      return { ...draft, sqlitePath: action.path, database: name || null, allTables: true, tables: [], structureOnly: [] };
    }
    case 'dbAccess':
      if (draft.dbAccess === action.access) return draft;
      return { ...draft, dbAccess: action.access, database: null, allTables: true, tables: [], structureOnly: [] };
    case 'dockerVolume':
      return {
        ...draft,
        kind: action.volume ? 'files' : draft.kind,
        dockerVolume: action.volume,
        volume: action.volume ? null : draft.volume,
        root: action.volume ? '' : draft.root,
      };
    case 'database':
      if (draft.database === action.database) return draft;
      return { ...draft, database: action.database, allTables: true, tables: [], structureOnly: [] };
    case 'tables': {
      const switched = draft.database !== action.database;
      return {
        ...draft,
        database: action.database,
        allTables: action.all,
        tables: action.all ? [] : action.tables,
        structureOnly: switched ? [] : draft.structureOnly.filter((t) => action.all || action.tables.includes(t)),
      };
    }
    case 'structureOnly': {
      const set = new Set(draft.structureOnly);
      if (action.on) set.add(action.table);
      else set.delete(action.table);
      return { ...draft, structureOnly: [...set] };
    }
    case 'root':
      return { ...draft, root: action.root };
    case 'globs':
      return { ...draft, include: action.include ?? draft.include, exclude: action.exclude ?? draft.exclude };
    case 'files':
      return {
        ...draft,
        followSymlinks: action.followSymlinks ?? draft.followSymlinks,
        preserveMetadata: action.preserveMetadata ?? draft.preserveMetadata,
        respectArkaignore: action.respectArkaignore ?? draft.respectArkaignore,
        respectGitignore: action.respectGitignore ?? draft.respectGitignore,
      };
    case 'schedule':
      return { ...draft, schedule: action.schedule };
    case 'retention':
      return { ...draft, retention: action.retention };
    case 'options':
      return { ...draft, options: { ...draft.options, ...action.options } };
    case 'targets':
      return { ...draft, targets: action.targets };
    case 'volume': {
      if (JSON.stringify(draft.volume) === JSON.stringify(action.volume)) return draft;
      // Off a removable volume, «Al conectarlo» no longer applies.
      const schedule = !action.volume && draft.schedule.mode === 'whenConnected' ? { mode: 'manual' as const } : draft.schedule;
      return { ...draft, volume: action.volume, schedule };
    }
    case 'hooks': {
      const rest = { ...draft.options };
      delete rest.hooks;
      const empty = !action.hooks.before && !action.hooks.after;
      return { ...draft, options: empty ? rest : { ...rest, hooks: action.hooks } };
    }
    case 'conditions': {
      const rest = { ...draft.options };
      delete rest.conditions;
      return { ...draft, options: action.conditions ? { ...rest, conditions: action.conditions } : rest };
    }
    case 'name':
      return { ...draft, name: action.name, nameTouched: action.touched ?? true };
    case 'enabled':
      return { ...draft, enabled: action.enabled };
  }
}

interface State {
  draft: WizardDraft;
  step: StepId;
  /** +1 forward, −1 back (slide direction). */
  direction: 1 | -1;
  dirty: boolean;
}

type Action = DraftAction | { type: 'goto'; step: StepId } | { type: 'reset'; draft: WizardDraft; step?: StepId };

function reducer(state: State, action: Action): State {
  if (action.type === 'goto') {
    if (action.step === state.step) return state;
    const direction = STEPS.indexOf(action.step) > STEPS.indexOf(state.step) ? 1 : -1;
    return { ...state, step: action.step, direction };
  }
  if (action.type === 'reset') return { draft: action.draft, step: action.step ?? 'server', direction: 1, dirty: false };
  const draft = draftReducer(state.draft, action);
  if (draft === state.draft) return state;
  // An automatic name suggestion is not a user change.
  const dirty = state.dirty || !(action.type === 'name' && action.touched === false);
  return { ...state, draft, dirty };
}

export function useWizardDraft(initial: WizardDraft, initialStep: StepId = 'server') {
  const [state, dispatch] = useReducer(reducer, { draft: initial, step: initialStep, direction: 1, dirty: false });
  const goto = useCallback((step: StepId) => dispatch({ type: 'goto', step }), []);
  const reset = useCallback((draft: WizardDraft, step?: StepId) => dispatch(step ? { type: 'reset', draft, step } : { type: 'reset', draft }), []);
  const send: (action: DraftAction) => void = dispatch;
  return { ...state, dispatch: send, goto, reset };
}
