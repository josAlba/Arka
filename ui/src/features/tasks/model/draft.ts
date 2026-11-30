/**
 * The wizard's working copy of a task and its conversions to/from the
 * contract (`PlanInputDto`, `PlanUpdateDto`, `PlanDto`). Pure functions.
 */
import { cleanHooks } from '@/features/daily/model/hooks';
import type {
  AccessKind,
  BackupOptionsDto,
  DockerVolumeSourceDto,
  LocalFolderDto,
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
import { optionsForKind } from '@/features/incremental/model';
import { draftToSchedule, scheduleToDraft, type ScheduleDraft } from '@/lib/schedule';

export const STEPS = ['server', 'resource', 'schedule', 'retention', 'destinations', 'options', 'summary'] as const;
export type StepId = (typeof STEPS)[number];

export interface WizardDraft {
  serverId: string | null;
  kind: ResourceKind;
  // Database source
  database: string | null;
  /** A SQLite database file (ADR-007) instead of a database server: through `local` or `sftp`. */
  sqlite: boolean;
  /** The path of the SQLite file (its name is the `database`). */
  sqlitePath: string;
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
  /** A Docker volume of the server (RF-58): a files source through the Docker access. */
  dockerVolume: DockerVolumeSourceDto | null;
  /** The database engine chosen when the server has several (MySQL, MongoDB, Redis…). */
  dbAccess: AccessKind | null;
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
    sqlite: false,
    sqlitePath: '',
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
    dockerVolume: null,
    dbAccess: null,
    schedule: { mode: 'weekly', days: [1, 2, 3, 4, 5, 6, 7], hour: 3, minute: 15 },
    retention: { ...RETENTION_PRESETS.recommended },
    options: { ...DEFAULT_OPTIONS },
    targets: [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' }],
    name: '',
    nameTouched: false,
    enabled: true,
  };
}

/** «Crear tarea de esta carpeta»: a files task of this computer at the folder of the server. */
export function draftFromFolder(serverId: string | null, folder: LocalFolderDto): WizardDraft {
  return { ...initialDraft(serverId), kind: 'files', root: folder.path, volume: folder.volume ? { ...folder.volume } : null };
}

/**
 * A new task of a database already chosen (the Bases de datos tab): its engine (`access`) or a
 * SQLite file (`sqlitePath`, whose name is the database).
 */
export function presetDraft(serverId: string | null, preset: { database: string; access?: AccessKind; sqlitePath?: string }): WizardDraft {
  const base = initialDraft(serverId);
  if (preset.sqlitePath) return { ...base, sqlite: true, sqlitePath: preset.sqlitePath, database: fileNameOf(preset.sqlitePath) || preset.database };
  return { ...base, database: preset.database, ...(preset.access ? { dbAccess: preset.access } : {}) };
}

/** Resource kinds a server can provide, from its accesses. */
export function kindsOf(accesses: readonly AccessKind[]): ResourceKind[] {
  const out: ResourceKind[] = [];
  // A database server, or a SQLite file reached through SFTP or this computer.
  if (canDbServer(accesses) || canSqlite(accesses)) out.push('database');
  if (accesses.includes('sftp') || accesses.includes('ftp') || accesses.includes('local')) out.push('files');
  return out;
}

/** Accesses that reach a SQLite file. */
const SQLITE_ACCESSES: readonly AccessKind[] = ['local', 'sftp'];

/** Accesses of a database server, in the order the wizard offers them. */
const DB_SERVER_ACCESSES: readonly AccessKind[] = ['mysql', 'postgres', 'mongo', 'redis'];

/** Whether a server can provide a SQLite file (this computer or SFTP). */
export function canSqlite(accesses: readonly AccessKind[]): boolean {
  return SQLITE_ACCESSES.some((a) => accesses.includes(a));
}

/** Whether a server has a database server access (MySQL, PostgreSQL, MongoDB or Redis). */
export function canDbServer(accesses: readonly AccessKind[]): boolean {
  return DB_SERVER_ACCESSES.some((a) => accesses.includes(a));
}

/** The access a kind uses on a server (first match); `sqlite`: a SQLite file of a database kind. */
export function accessFor(kind: ResourceKind, accesses: readonly AccessKind[], sqlite = false): AccessKind | null {
  const order: readonly AccessKind[] = kind === 'database' ? (sqlite ? SQLITE_ACCESSES : DB_SERVER_ACCESSES) : ['sftp', 'local', 'ftp'];
  return order.find((a) => accesses.includes(a)) ?? null;
}

/**
 * The access of the draft: Docker for a Docker volume (RF-58), the chosen engine of a database
 * server, else the one of its kind (a SQLite file: this computer or SFTP).
 */
export function draftAccess(
  draft: Pick<WizardDraft, 'kind' | 'dockerVolume'> & Partial<Pick<WizardDraft, 'dbAccess' | 'sqlite'>>,
  accesses: readonly AccessKind[],
): AccessKind | null {
  if (draft.kind === 'files' && draft.dockerVolume) return accesses.includes('docker') ? 'docker' : null;
  if (draft.kind === 'database' && !draft.sqlite && draft.dbAccess && accesses.includes(draft.dbAccess)) return draft.dbAccess;
  return accessFor(draft.kind, accesses, draft.sqlite ?? false);
}

/** The database server accesses of a server, in the order the wizard offers them. */
export function databaseAccesses(accesses: readonly AccessKind[]): AccessKind[] {
  return DB_SERVER_ACCESSES.filter((a) => accesses.includes(a));
}

/** The server can copy Docker volumes (it has a Docker access). */
export function hasDockerVolumes(accesses: readonly AccessKind[]): boolean {
  return accesses.includes('docker');
}

/** The file name of a path (`/var/lib/app/data.db` → `data.db`). */
export function fileNameOf(path: string): string {
  return path.trim().replace(/[\\/]+$/, '').split(/[\\/]/).pop() ?? '';
}

const SQLITE_LABEL = 'SQLite';
const ACCESS_LABEL: Record<AccessKind, string> = {
  mysql: 'MySQL',
  postgres: 'PostgreSQL',
  sftp: 'SFTP',
  ftp: 'FTP',
  local: 'Local',
  docker: 'Docker',
  mongo: 'MongoDB',
  redis: 'Redis',
};

/** "shop (MySQL)" / "/var/www (SFTP)" — the name suggested until the user types one. */
export function suggestName(draft: WizardDraft, accesses: readonly AccessKind[]): string {
  const access = draftAccess(draft, accesses);
  const title = draft.kind === 'database' ? draft.database : draft.dockerVolume ? draft.dockerVolume.name : draft.root.trim();
  if (!title || !access) return '';
  return `${title} (${draft.kind === 'database' && draft.sqlite ? SQLITE_LABEL : ACCESS_LABEL[access]})`;
}

export function draftToSource(draft: WizardDraft, accesses: readonly AccessKind[]): SourceDto | null {
  const access = draftAccess(draft, accesses);
  if (!access) return null;
  if (draft.kind === 'database' && draft.sqlite) {
    const path = draft.sqlitePath.trim();
    if (!path || (access !== 'local' && access !== 'sftp')) return null;
    return {
      kind: 'database',
      access,
      database: fileNameOf(path),
      selection: { all: draft.allTables, tables: draft.allTables ? [] : [...draft.tables], structureOnly: [...draft.structureOnly] },
      file: { path, ...(access === 'local' && draft.volume ? { volume: { ...draft.volume } } : {}) },
    };
  }
  if (draft.kind === 'database') {
    if (!draft.database || (access !== 'mysql' && access !== 'postgres' && access !== 'mongo' && access !== 'redis')) return null;
    // A Redis copy is always the whole RDB.
    const all = access === 'redis' || draft.allTables;
    return {
      kind: 'database',
      access,
      database: draft.database,
      selection: {
        all,
        tables: all ? [] : [...draft.tables],
        structureOnly: access === 'mongo' || access === 'redis' ? [] : [...draft.structureOnly],
      },
    };
  }
  if (access === 'docker') {
    if (!draft.dockerVolume?.name) return null;
    return {
      kind: 'files',
      access: 'docker',
      root: '',
      include: draft.include.filter((g) => g.trim() !== ''),
      exclude: draft.exclude.filter((g) => g.trim() !== ''),
      followSymlinks: draft.followSymlinks,
      preserveMetadata: draft.preserveMetadata,
      respectArkaignore: draft.respectArkaignore,
      respectGitignore: draft.respectGitignore,
      dockerVolume: { ...draft.dockerVolume },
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
    options: cleanOptions(draft.options, draft.kind),
    enabled: draft.enabled,
    targets: draft.targets.map((t) => ({ ...t })),
  };
}

export function draftToUpdate(draft: WizardDraft): PlanUpdateDto {
  return {
    ...(canEditSelection(draft)
      ? {
          fileSelection: {
            include: draft.include.filter((g) => g.trim() !== ''),
            exclude: draft.exclude.filter((g) => g.trim() !== ''),
            respectArkaignore: draft.respectArkaignore,
            respectGitignore: draft.respectGitignore,
          },
        }
      : {}),
    name: draft.name.trim(),
    schedule: draftToSchedule(draft.schedule),
    retention: draft.retention,
    options: cleanOptions(draft.options, draft.kind),
    enabled: draft.enabled,
    targets: draft.targets.map((t) => ({ ...t })),
  };
}

/**
 * An existing task whose files selection can be edited (SDD §6.3.2): a folder of SFTP, FTP or this
 * computer. The folder itself, a database or a Docker volume stay as they are.
 */
export function canEditSelection(draft: Pick<WizardDraft, 'kind' | 'dockerVolume'>): boolean {
  return draft.kind === 'files' && draft.dockerVolume === null;
}

/** Loads an existing task into the wizard (edit mode). */
export function draftFromPlan(plan: PlanDto): WizardDraft {
  const base = initialDraft(plan.serverId);
  const src = plan.source;
  return {
    ...base,
    kind: src.kind,
    ...(src.kind === 'database'
      ? {
          dbAccess: src.file ? null : src.access,
          database: src.database,
          allTables: src.selection.all,
          tables: [...src.selection.tables],
          structureOnly: [...src.selection.structureOnly],
          ...(src.file ? { sqlite: true, sqlitePath: src.file.path, volume: src.file.volume ? { ...src.file.volume } : null } : {}),
        }
      : {
          root: src.root,
          include: [...src.include],
          exclude: [...src.exclude],
          followSymlinks: src.followSymlinks,
          preserveMetadata: src.preserveMetadata,
          respectArkaignore: src.respectArkaignore ?? true,
          respectGitignore: src.respectGitignore ?? false,
          volume: src.volume ? { ...src.volume } : null,
          dockerVolume: src.dockerVolume ? { ...src.dockerVolume } : null,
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

/**
 * The options to save: scripts without empty programs or arguments (SDD §10.12), and the backup
 * mode only where it applies (a database always goes in a zip, ADR-013).
 */
function cleanOptions(options: BackupOptionsDto, kind: ResourceKind): BackupOptionsDto {
  const rest = optionsForKind(options, kind);
  delete rest.hooks;
  const hooks = cleanHooks(options.hooks);
  return hooks ? { ...rest, hooks } : rest;
}
