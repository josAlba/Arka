/**
 * The wizard's working copy of a task and its conversions to/from the
 * contract (`PlanInputDto`, `PlanUpdateDto`, `PlanDto`). Pure functions.
 */
import { cleanHooks } from '@/features/daily/model/hooks';
import type {
  AccessKind,
  BackupOptionsDto,
  PlanDto,
  PlanInputDto,
  PlanTargetDto,
  PlanUpdateDto,
  ResourceKind,
  RetentionPolicyDto,
  ServerDto,
  SourceDto,
  VolumeRefDto,
} from '@/lib/contracts';
import { THIS_MAC_DESTINATION } from '@/lib/contracts-destinations';
import { RETENTION_PRESETS } from '@/lib/retention-format';
import { draftToSchedule, scheduleToDraft, type ScheduleDraft } from '@/lib/schedule';

export const STEPS = ['server', 'resource', 'schedule', 'retention', 'destinations', 'options', 'summary'] as const;
export type StepId = (typeof STEPS)[number];

export interface WizardDraft {
  serverId: string | null;
  kind: ResourceKind;
  // Database source
  database: string | null;
  allTables: boolean;
  tables: string[];
  structureOnly: string[];
  // Files source
  root: string;
  include: string[];
  exclude: string[];
  followSymlinks: boolean;
  preserveMetadata: boolean;
  /** The ignore files of the source (SDD §6.3.2). */
  respectArkaignore: boolean;
  respectGitignore: boolean;
  /** The removable volume of a local root (SDD §6.3.1), from `LocateVolume`. */
  volume: VolumeRefDto | null;
  // Rest of the plan
  schedule: ScheduleDraft;
  retention: RetentionPolicyDto;
  options: BackupOptionsDto;
  /** Primary first, then the copies (SDD §6.3). */
  targets: PlanTargetDto[];
  name: string;
  /** The user typed a name: stop suggesting one. */
  nameTouched: boolean;
  enabled: boolean;
}

export const DEFAULT_OPTIONS: BackupOptionsDto = { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 };

export function initialDraft(serverId: string | null = null): WizardDraft {
  return {
    serverId,
    kind: 'database',
    database: null,
    allTables: true,
    tables: [],
    structureOnly: [],
    root: '',
    include: [],
    exclude: ['node_modules/', '*.log'],
    followSymlinks: false,
    preserveMetadata: true,
    respectArkaignore: true,
    respectGitignore: false,
    volume: null,
    schedule: { mode: 'weekly', days: [1, 2, 3, 4, 5, 6, 7], hour: 3, minute: 15 },
    retention: { ...RETENTION_PRESETS.recommended },
    options: { ...DEFAULT_OPTIONS },
    targets: [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' }],
    name: '',
    nameTouched: false,
    enabled: true,
  };
}

/** Resource kinds a server can provide, from its accesses. */
export function kindsOf(accesses: readonly AccessKind[]): ResourceKind[] {
  const out: ResourceKind[] = [];
  if (accesses.includes('mysql') || accesses.includes('postgres')) out.push('database');
  if (accesses.includes('sftp') || accesses.includes('ftp') || accesses.includes('local')) out.push('files');
  return out;
}

/** The access a kind uses on a server (first match). */
export function accessFor(kind: ResourceKind, accesses: readonly AccessKind[]): AccessKind | null {
  const order: AccessKind[] = kind === 'database' ? ['mysql', 'postgres'] : ['sftp', 'local', 'ftp'];
  return order.find((a) => accesses.includes(a)) ?? null;
}

const ACCESS_LABEL: Record<AccessKind, string> = { mysql: 'MySQL', postgres: 'PostgreSQL', sftp: 'SFTP', ftp: 'FTP', local: 'Local', docker: 'Docker' };

/** "shop (MySQL)" / "/var/www (SFTP)" — the name suggested until the user types one. */
export function suggestName(draft: WizardDraft, accesses: readonly AccessKind[]): string {
  const access = accessFor(draft.kind, accesses);
  const title = draft.kind === 'database' ? draft.database : draft.root.trim();
  if (!title || !access) return '';
  return `${title} (${ACCESS_LABEL[access]})`;
}

export function draftToSource(draft: WizardDraft, accesses: readonly AccessKind[]): SourceDto | null {
  const access = accessFor(draft.kind, accesses);
  if (!access) return null;
  if (draft.kind === 'database') {
    if (!draft.database || (access !== 'mysql' && access !== 'postgres')) return null;
    return {
      kind: 'database',
      access,
      database: draft.database,
      selection: {
        all: draft.allTables,
        tables: draft.allTables ? [] : [...draft.tables],
        structureOnly: [...draft.structureOnly],
      },
    };
  }
  if (access !== 'sftp' && access !== 'ftp' && access !== 'local') return null;
  return {
    kind: 'files',
    access,
    root: draft.root.trim(),
    include: draft.include.filter((g) => g.trim() !== ''),
    exclude: draft.exclude.filter((g) => g.trim() !== ''),
    followSymlinks: draft.followSymlinks,
    preserveMetadata: draft.preserveMetadata,
    respectArkaignore: draft.respectArkaignore,
    respectGitignore: draft.respectGitignore,
    ...(access === 'local' && draft.volume ? { volume: { ...draft.volume } } : {}),
  };
}

export function draftToInput(draft: WizardDraft, server: Pick<ServerDto, 'id' | 'accesses'>): PlanInputDto | null {
  const source = draftToSource(draft, server.accesses);
  if (!source) return null;
  return {
    name: draft.name.trim(),
    serverId: server.id,
    source,
    schedule: draftToSchedule(draft.schedule),
    retention: draft.retention,
    options: cleanOptions(draft.options),
    enabled: draft.enabled,
    targets: draft.targets.map((t) => ({ ...t })),
  };
}

export function draftToUpdate(draft: WizardDraft): PlanUpdateDto {
  return {
    name: draft.name.trim(),
    schedule: draftToSchedule(draft.schedule),
    retention: draft.retention,
    options: cleanOptions(draft.options),
    enabled: draft.enabled,
    targets: draft.targets.map((t) => ({ ...t })),
  };
}

/** Loads an existing task into the wizard (edit mode). */
export function draftFromPlan(plan: PlanDto): WizardDraft {
  const base = initialDraft(plan.serverId);
  const src = plan.source;
  return {
    ...base,
    kind: src.kind,
    ...(src.kind === 'database'
      ? { database: src.database, allTables: src.selection.all, tables: [...src.selection.tables], structureOnly: [...src.selection.structureOnly] }
      : {
          root: src.root,
          include: [...src.include],
          exclude: [...src.exclude],
          followSymlinks: src.followSymlinks,
          preserveMetadata: src.preserveMetadata,
          respectArkaignore: src.respectArkaignore ?? true,
          respectGitignore: src.respectGitignore ?? false,
          volume: src.volume ? { ...src.volume } : null,
        }),
    schedule: scheduleToDraft(plan.schedule),
    retention: structuredClone(plan.retention),
    options: { ...plan.options },
    targets: plan.targets && plan.targets.length > 0 ? structuredClone(plan.targets) : base.targets,
    name: plan.name,
    nameTouched: true,
    enabled: plan.enabled,
  };
}

/** `base`, or `base 2`, `base 3`… — the first one no other task of the server uses. */
export function uniqueName(base: string, taken: readonly string[]): string {
  if (!base) return base;
  const used = new Set(taken.map((n) => n.trim().toLowerCase()));
  if (!used.has(base.toLowerCase())) return base;
  for (let i = 2; ; i++) {
    const candidate = `${base} ${i}`;
    if (!used.has(candidate.toLowerCase())) return candidate;
  }
}

/** The options to save: scripts without empty programs or arguments (SDD §10.12). */
function cleanOptions(options: BackupOptionsDto): BackupOptionsDto {
  const rest = { ...options };
  delete rest.hooks;
  const hooks = cleanHooks(options.hooks);
  return hooks ? { ...rest, hooks } : rest;
}
