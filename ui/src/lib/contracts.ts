/**
 * UI ⇄ backend contract.
 *
 * The Rust DTOs (`crates/application/src/dto`) reproduce these types field by field
 * (`serde(rename_all = "camelCase")` + specta). The later blocks add the event
 * payloads (SDD §15) and the screens.
 */
import type { VersionDrillDto } from './contracts-drill';
import type { HooksInput, RunConditionsInput } from './contracts-daily';

import type { NotificationSettingsDto, VerificationStatusDto } from './contracts-ops';
import type { DockerAccessConfigDto, DockerAccessInputDto } from './contracts-containers';
import type { LowSpacePolicyDto } from './contracts-alerts';
import type { DestinationDto, VersionCopyDto } from './contracts-destinations';

// ---------------------------------------------------------------------------
// Core contract — keep in step with the Rust DTOs.
// ---------------------------------------------------------------------------

export type Health = 'online' | 'degraded' | 'offline' | 'unknown';
export type AccessKind = 'mysql' | 'postgres' | 'sftp' | 'ftp' | 'local' | 'docker' | 'mongo' | 'redis';
/**
 * `restoring` (SDD §14.3, phase R): the schematic already draws it (reversed particles, ⟲);
 * the backend starts sending it with the restore pipeline.
 */
export type LineState = 'copying' | 'restoring' | 'healthy' | 'pending' | 'warning' | 'error' | 'offline' | 'disabled';
export type RunPhase = 'preparing' | 'extracting' | 'compressing' | 'verifying' | 'storing' | 'cataloging' | 'retention' | 'cleanup';
export type MacModel = 'mac-mini' | 'macbook' | 'imac' | 'mac-studio' | 'mac-pro' | 'windows-pc' | 'other';

export interface LocalNodeDto {
  hostName: string; model: MacModel; repositoryPath: string; mounted: boolean;
  totalBytes: number; freeBytes: number; usedByArkaBytes: number;
  versionCount: number; activeRuns: number;
}
export interface ServerNodeDto {
  id: string; name: string; host: string; health: Health; latencyMs?: number;
  offlineSince?: string; accesses: AccessKind[];
  /** Server group (SDD §6.10). Absent = "Sin grupo". */
  groupId?: string;
  /** Colour (already resolved: own → group → accent) and icon (SDD §6.13). */
  identity: IdentityDto;
}
export interface ResourceNodeDto {
  id: string;                 // = planId
  serverId: string; kind: 'database' | 'files'; access: AccessKind;
  title: string;              // "shop" | "/var/www"
  engine?: 'mysql' | 'postgres' | 'sqlite' | 'mongodb' | 'redis'; engineVersion?: string;
  /** A Docker volume copied as files (RF-58; `access: 'docker'`, `title` = its name). */
  dockerVolume?: boolean;
  sizeBytes?: number; itemCount?: number;          // tablas o ficheros
  lastRun?: { at: string; outcome: 'succeeded' | 'failed' | 'warnings'; durationMs: number; error?: string };
  nextRunAt?: string; scheduleLabel: string;       // "Cada día a las 03:15"
  versionsKept: number; versionsMax?: number; storedBytes: number;
  enabled: boolean; lineState: LineState; activeRunId?: string;
  /** Identity of its server: its line is painted with it. */
  identity: IdentityDto;
  /** Transit lock of its server → Mac line (SDD §14.3). Absent: this same Mac. */
  transit?: TransitDto;
  /** Versions in `corrupt` or `missing` (RF-22): the line turns `warning`. */
  damagedVersions?: number;
  /** Its destinations (SDD §14.3: hovering highlights them). Absent or empty: only Este Mac. */
  targets?: { destinationId: string; role: string }[];
  /** The removable volume of the source (SDD §6.3.1). */
  sourceVolume?: { label: string; mounted: boolean; whenConnected: boolean };
  /** How its task stores the versions (ADR-013): `dedup` shows the "Incremental" badge. */
  format?: VersionFormat;
}
/** How the data travels from the server to this Mac. */
export type TransitChannel = 'ssh' | 'sshTunnel' | 'tls' | 'tlsIfOffered' | 'ftps' | 'plainFtp' | 'plainDatabase';
/**
 * How safe that is (SDD §14.3): `verified` (encrypted to a checked server: closed lock),
 * `unverified` (encrypted, certificate never checked: closed lock with a warning) or `open`
 * (in clear, or it may be: open lock).
 */
export type TransitSecurity = 'verified' | 'unverified' | 'open';
/** `encrypted` is `security !== 'open'`. */
export interface TransitDto { encrypted: boolean; security: TransitSecurity; channel: TransitChannel }
export interface SchematicDto {
  localNode: LocalNodeDto; servers: ServerNodeDto[]; resources: ResourceNodeDto[];
  /** Server groups by position. Absent or empty: the schematic has no containers. */
  groups?: ServerGroupDto[];
  /** The destinations (fourth column, SDD §14.3). Only Este Mac: the schematic does not change. */
  destinations?: DestinationDto[];
}

/** What Preparing is doing now (SDD §10.4). */
export type PreparingStep = 'connecting' | 'listing' | 'estimatingDatabase' | 'checkingDestination' | 'runningHook';
export interface RunProgressDto {
  retryAttempt?: number; percent?: number; filesPerSecond?: number;
  runId: string; planId: string; serverId: string; phase: RunPhase;
  bytesDone: number; bytesTotal?: number; itemsDone: number; itemsTotal?: number;
  throughputBps: number; etaS?: number; currentItem?: string;
  /** Preparing: the step. While walking the source, `itemsDone` counts the files found and
   * `currentItem` is the folder being read. */
  step?: PreparingStep;
  /** Preparing: bytes of the files found and folders read so far. */
  foundBytes?: number; foundDirs?: number;
}
export interface RunStateEvent { runId: string; planId: string; serverId: string;
  state: 'queued' | 'running' | 'retrying' | 'succeeded' | 'failed' | 'cancelling' | 'cancelled' | 'skipped'; phase?: RunPhase }

export interface VersionDto {
  id: string; planId: string; planName: string; serverId: string; serverName: string;
  kind: 'database' | 'files'; createdAt: string; file: string; absolutePath: string;
  originalSize: number; storedSize: number; sha256: string; durationMs: number;
  contents: string;           // "42 tablas · 1,8 M filas" (ya formateado)
  pinned: boolean; status: 'available' | 'missing' | 'corrupt' | 'deleted';
  deletedReason?: string; trigger: 'manual' | 'scheduled' | 'retry'; warnings: number;
  /** The run that produced it (the real backend sends it; the mock does not). */
  runId?: string;
  /** Its copies, one per destination (SDD §8.1). */
  copies?: VersionCopyDto[];
  /** Its last restore drill (SDD §10.11): "Restauración probada hace 3 días ✓". */
  drill?: VersionDrillDto;
  /** Zip (absent) or incremental (ADR-013). */
  format?: VersionFormat;
  /** What an incremental version read, reused and added. */
  dedup?: DedupStatsDto;
}

/** How a task stores its versions (ADR-013): a zip per copy, or incremental and deduplicated. */
export type VersionFormat = 'zip' | 'dedup';

/** The statistics of an incremental version (`DedupStats`, SDD §6.5). */
export interface DedupStatsDto {
  /** What its files take without deduplicating (= `originalSize`). */
  logicalBytes: number;
  newRawBytes: number;
  /** What it added to its primary destination (= `storedSize`). */
  newStoredBytes: number;
  reusedBytes: number;
  filesRead: number;
  filesReused: number;
  chunksTotal: number;
  chunksNew: number;
  keyId: string;
  /** It read every file (the first copy, or a periodic full read). */
  fullRead: boolean;
}
export interface ActivityDto {
  id: number; ts: string; category: 'run' | 'retention' | 'health' | 'config' | 'system' | 'restore' | 'terminal' | 'files' | 'git' | 'containers';
  level: 'info' | 'warn' | 'error'; serverId?: string; planId?: string; runId?: string;
  versionId?: string; message: string;
}
/** Opaque position in the activity log (keyset pagination by `(ts, id)`). */
export interface ActivityCursorDto { ts: string; id: number }
/** One page of the activity log, newest first, and where the next one starts. */
export interface ActivityPageDto {
  items: ActivityDto[];
  hasMore: boolean;
  nextCursor?: ActivityCursorDto;
}

// ---------------------------------------------------------------------------
// Appearance of servers and groups (SDD §6.10.1, §6.13, §14.3, §14.5).
// ---------------------------------------------------------------------------

/** A tone of the identity palette (CSS token `--identity-N`). */
export type PaletteColor =
  | 'identity-1' | 'identity-2' | 'identity-3' | 'identity-4' | 'identity-5' | 'identity-6'
  | 'identity-7' | 'identity-8' | 'identity-9' | 'identity-10' | 'identity-11' | 'identity-12';

/** A colour: a tone of the palette or a free OKLCH hue (reds and ambers shift). */
export type IdentityColor = { kind: 'palette'; color: PaletteColor } | { kind: 'custom'; hue: number };

/** An icon: a key of the closed library or an uploaded image. */
export type IconRef = { kind: 'library'; key: string } | { kind: 'image'; id: string };

/** Where a resolved colour comes from. */
export type IdentitySource = 'own' | 'group' | 'accent';

/** The identity something is painted with (resolved by the backend). */
export interface IdentityDto {
  /** Absent = the app accent. */
  color?: IdentityColor;
  /** OKLCH hue to paint with. */
  hue: number;
  source: IdentitySource;
  /** Its own icon (absent = the default of its kind). */
  icon?: IconRef;
}

/** `SetServerAppearance` / `SetServerGroupAppearance`: absent fields inherit. */
export interface AppearanceDto { color?: IdentityColor; icon?: IconRef }

/** `UploadImage`: the id of the normalised PNG (the same for identical images). */
export interface UploadedImageDto { id: string; size: number; bytes: number }

// ---------------------------------------------------------------------------
// Server groups (SDD §6.10, §9.2–9.3, §14.3).
// ---------------------------------------------------------------------------

/** Value of the group filters that selects the servers without a group ("Sin grupo"). */
export const UNGROUPED = 'ungrouped';

/** `ListServerGroups` (also `SchematicDto.groups`): a group with its aggregates. */
export interface ServerGroupDto {
  id: string; name: string;
  /** Own colour (or the accent) and icon. */
  identity: IdentityDto;
  /** 0-based, consecutive. */
  position: number;
  serverCount: number; planCount: number;
  /** Enabled tasks (the "Activar / Desactivar" switch of the header). */
  enabledPlanCount: number;
  /** Tasks copying now. */
  copyingCount: number;
  /** Most relevant state of its tasks (same priority as a folded server). */
  state: LineState;
  /** Space its versions use on this Mac. */
  storedBytes: number;
}

/** `RunServerGroupNow` ("Copiar todo ahora"). */
export interface GroupRunResultDto {
  /** Runs queued. */
  queued: number;
  /** Tasks that were already copying (recorded as skipped). */
  alreadyRunning: number;
  /** Enabled tasks whose server is offline. */
  offline: number;
}

// ---------------------------------------------------------------------------
// Event payloads (SDD §15) and the panel detail.
// ---------------------------------------------------------------------------

export type RunState = RunStateEvent['state'];

/** `server://health` — SDD §15: `{ server_id, health }`. */
export interface ServerHealthEvent { serverId: string; health: Health; latencyMs?: number; offlineSince?: string }

/** `repository://status` — SDD §15: `{ mounted, free, used_by_arka }`. */
export interface RepositoryStatusEvent { mounted: boolean; freeBytes: number; usedByArkaBytes: number }

/** `readmodel://invalidated` — query keys to refetch. */
export interface ReadModelInvalidatedEvent { keys: string[][] }

/** One slice of the resource breakdown (tables of a DB, file types of a tree). */
export interface BreakdownItemDto { label: string; bytes: number; items?: number }

/** Side panel of a resource (`GetPlanDetail`): the node plus history and breakdown. */
export interface PlanDetailDto {
  resource: ResourceNodeDto;
  server: ServerNodeDto;
  retentionLabel: string;            // "Últimas 7 copias" (ya formateado)
  versions: VersionDto[];            // newest first, deleted included
  breakdown: BreakdownItemDto[];     // biggest first
}

// ---------------------------------------------------------------------------
// Screens: Tasks, Servers, Registro and Settings.
// Names follow SDD §9.2–9.3; the Rust equivalents serialize in camelCase.
// Every timestamp is an ISO-8601 string in UTC; every size is in bytes.
// ---------------------------------------------------------------------------

export type ResourceKind = 'database' | 'files';
export type VersionStatus = VersionDto['status'];
export type VersionTrigger = VersionDto['trigger'];
export type ActivityCategory = ActivityDto['category'];
export type ActivityLevel = ActivityDto['level'];

// --- Schedule (SDD §6.3 `Schedule = Manual | Cron(CronExpr) | Interval(Duration)`) ---

/**
 * When a task runs. The visual "days + time" picker of the wizard is stored as
 * a cron expression (`"15 3 * * 1,3,5"`); the UI reads it back for editing.
 * Invariant (domain): a cron can not fire twice within 5 minutes.
 */
export type ScheduleDto =
  | { kind: 'manual' }
  | { kind: 'cron'; expression: string }
  | { kind: 'interval'; everyMinutes: number }
  /** «Al conectarlo» (SDD §6.3.1): when the removable volume of the source is plugged in. */
  | { kind: 'whenConnected'; minIntervalHours: number };

// --- Retention (SDD §7.1) ---

/** Grandfather-father-son quotas: how many of the newest per day / ISO week / month / year. */
export interface GfsDto { daily: number; weekly: number; monthly: number; yearly: number }

/**
 * `RetentionPolicy`. Every rule is optional; with no `keep*` rule and no `gfs`
 * everything is kept. `minKeep` (≥ 1) is the safety net of `maxTotalBytes`.
 */
export interface RetentionPolicyDto {
  keepLast?: number;
  keepWithinDays?: number;
  gfs?: GfsDto;
  maxTotalBytes?: number;
  minKeep: number;
}

/** Why a version survives a retention pass (SDD §7.2, point 2), or why it was deleted. */
export type RetentionReason =
  | 'pinned' | 'latest' | 'keepLast' | 'keepWithin' | 'daily' | 'weekly' | 'monthly' | 'yearly' | 'noRules' | 'minKeep';
export type DeletionCause = 'rules' | 'quota';

// --- Source (SDD §6.3 `Source`) ---

/**
 * Tables of a database. `all = true` copies every table (also the ones created
 * later); otherwise only `tables`. `structureOnly` lists the tables whose data
 * is excluded (only `CREATE TABLE` is dumped) — `exclude_data` in the domain.
 */
export interface TableSelectionDto { all: boolean; tables: string[]; structureOnly: string[] }

export type SourceDto =
  | {
      kind: 'database'; access: 'mysql' | 'postgres' | 'docker' | 'mongo' | 'redis' | 'local' | 'sftp'; database: string; selection: TableSelectionDto;
      /** A database inside a Docker container, dumped with `docker exec` (RF-33; `access: 'docker'`). */
      container?: DbContainerDto;
      /** A SQLite database file of this computer or of an SFTP server (ADR-007; `access: 'local' | 'sftp'`, `database` = its file name). */
      file?: SqliteFileDto;
    }
  | {
      kind: 'files'; access: 'sftp' | 'ftp' | 'local' | 'docker'; root: string;
      include: string[]; exclude: string[]; followSymlinks: boolean; preserveMetadata: boolean;
      /** The removable volume of a local source (SDD §6.3.1). */
      volume?: VolumeRefDto;
      /** Respect the `.arkaignore` files of the source (SDD §6.3.2). Absent = yes. */
      respectArkaignore?: boolean;
      /** Respect its `.gitignore` files too. Absent = no. */
      respectGitignore?: boolean;
      /** A Docker volume of the server (RF-58; `access: 'docker'`, `root` its mount point). */
      dockerVolume?: DockerVolumeSourceDto;
    };

/** The Docker volume of a files source and whether its containers are paused during the copy. */
export interface DockerVolumeSourceDto { name: string; pauseContainers: boolean }
/** A volume of the Docker engine of a server (`ListDockerVolumes`). */
export interface DockerVolumeDto { name: string; driver: string; mountpoint: string; users: { name: string; running: boolean }[] }
/** Name of a MongoDB source that copies every database (the whole instance, `--oplog` on a replica set). */
export const MONGO_ALL_DATABASES = '*';
/** Name of a Redis source: the whole RDB. */
export const REDIS_SOURCE = 'redis';

/** A folder of a removable volume: its UUID, the path relative to its root and its name. */
export interface VolumeRefDto { uuid: string; relativeRoot: string; label: string }
/** A SQLite database file: its path and, on this computer, its removable volume (`relativeRoot` = the file inside it). */
/** The folder of the `Local` access of a server: its path and, on a removable volume, the volume. */
export interface LocalFolderDto { path: string; volume?: VolumeRefDto }

export interface SqliteFileDto { path: string; volume?: VolumeRefDto }
/** The container of a database source: its name, engine and login (the password is in the keychain). */
export interface DbContainerDto { name: string; engine: 'mysql' | 'postgres'; user: string }

/** `BackupOptions`: compression and robustness (encryption is phase 2). */
export interface BackupOptionsDto {
  method: 'deflate' | 'zstd';
  /** 0 = fastest … 9 = smallest. */
  compressionLevel: number;
  /** Whole-run timeout. */
  timeoutMinutes: number;
  /** Extra attempts after a transient failure (0–5). */
  retries: number;
  /** Scripts before and after the copy (SDD §10.12); absent: none. */
  hooks?: HooksInput;
  /** Run conditions of this task (SDD §10.13); absent: the general ones of Ajustes. */
  conditions?: RunConditionsInput;
  /** Backup mode of a files task (ADR-013); absent: a zip (when editing: the mode it had). */
  format?: VersionFormat;
  /** Incremental mode: days between full reads of every file (1–365; absent: 30). */
  fullReadEveryDays?: number;
}

// --- Plans (`ListPlans`, `CreatePlan`, `UpdatePlan`, …) ---

/** A task as the Tasks screen and the wizard see it: definition + projected state. */
export interface PlanDto {
  id: string; name: string; serverId: string; serverName: string;
  /** Group of its server (absent = "Sin grupo"). */
  groupId?: string;
  /** Identity of its server (absent with old fixtures: the accent). */
  serverIdentity?: IdentityDto;
  source: SourceDto; schedule: ScheduleDto; retention: RetentionPolicyDto; options: BackupOptionsDto;
  enabled: boolean;
  /** Absent with the real backend (`GetPlan` does not return it). */
  createdAt?: string;
  // Projection (same values as the schematic resource node).
  lineState: LineState; activeRunId?: string;
  lastRun?: ResourceNodeDto['lastRun']; nextRunAt?: string;
  sizeBytes?: number; itemCount?: number;
  versionsKept: number; versionsMax?: number; storedBytes: number;
  /** Its destinations, the primary first (absent: only Este Mac). */
  targets?: PlanTargetDto[];
}

/** A destination of a task (SDD §6.3) with its own retention, or the task's (`undefined`). */
export interface PlanTargetDto { destinationId: string; role: 'primary' | 'copy'; retention?: RetentionPolicyDto }

/** `CreatePlan`. The repository folder is derived from server + source and never changes. */
export interface PlanInputDto {
  name: string; serverId: string; source: SourceDto; schedule: ScheduleDto;
  retention: RetentionPolicyDto; options: BackupOptionsDto; enabled: boolean;
  /** `ChangePlanTargets` after saving (absent: unchanged / only Este Mac). */
  targets?: PlanTargetDto[];
}
/**
 * What can change in the files selection of an existing task (SDD §6.3.2): its globs and which
 * ignore files it respects. The folder (the resource) never changes.
 */
export interface FileSelectionEditDto { include: string[]; exclude: string[]; respectArkaignore: boolean; respectGitignore: boolean }

/** `UpdatePlan`: the server and the resource of a task can not change (domain rule); a files task may change its selection. */
export type PlanUpdateDto = Omit<PlanInputDto, 'serverId' | 'source'> & { fileSelection?: FileSelectionEditDto };

// --- Servers (`ListServers`, `RegisterServer`, `TestAccess`, `TrustHostKey`, …) ---

export type TlsMode = 'disabled' | 'preferred' | 'required';

/** FTP security: plain FTP is allowed, with a warning (open lock). */
export type FtpSecurity = 'plain' | 'explicitTls' | 'implicitTls';

/**
 * The SSH tunnel of a database access, as stored (SDD §6.2): where SSH goes (`server`, the
 * server itself, or a `bastion`), with which login (`own`, or the `sftp` access of the server)
 * and where the database is as seen from there (`dbHost`). `host`, `port`, `user` and `auth` are
 * the SSH login actually used: the server's host with `via: 'server'`, the SFTP login with
 * `credentials: 'sftp'`.
 */
export interface TunnelConfigDto {
  via: TunnelVia;
  credentials: TunnelCredentials;
  host: string; port: number; user: string; auth: 'password' | 'key';
  privateKeyPath?: string;
  /** Trusted host key of the SSH host (TOFU). Absent until trusted. */
  hostKey?: string;
  /** The database host as seen from the SSH host (`127.0.0.1` through the server itself). */
  dbHost: string;
}

export type TunnelVia = 'server' | 'bastion';
export type TunnelCredentials = 'own' | 'sftp';

/** The bastion an SFTP access jumps through (`ProxyJump`), as stored. */
export interface SftpJumpConfigDto {
  host: string;
  port: number;
  user: string;
  auth: 'password' | 'key';
  privateKeyPath?: string;
  /** Trusted host key of the bastion (TOFU). Absent until trusted. */
  hostKey?: string;
}

/** The SFTP jump as sent by the form. A missing secret keeps the stored one. */
export interface SftpJumpInputDto {
  host: string;
  port: number;
  user: string;
  auth: 'password' | 'key';
  password?: string;
  privateKeyPath?: string;
  passphrase?: string;
}

interface TunnelInputBase {
  via: TunnelVia;
  /** The bastion (only with `via: 'bastion'`). */
  host?: string;
  /** Empty: `127.0.0.1` through the server itself, the server's host through a bastion. */
  dbHost?: string;
}

/** The SSH tunnel as sent by the form. A missing secret keeps the stored one. */
export type TunnelInputDto =
  | (TunnelInputBase & { credentials: 'sftp' })
  | (TunnelInputBase & { credentials: 'own'; port: number; user: string; auth: 'password'; password?: string })
  | (TunnelInputBase & { credentials: 'own'; port: number; user: string; auth: 'key'; privateKeyPath: string; passphrase?: string });

/**
 * The access whose user and password another one uses (SDD §6.2): «Usar el usuario y la
 * contraseña de SFTP». A reference to its keychain item, not a copy.
 */
export type LoginLender = 'sftp' | 'ftp';

/** A database access as stored (MySQL or PostgreSQL). */
export interface DbAccessConfigDto<K extends 'mysql' | 'postgres' = 'mysql' | 'postgres'> {
  kind: K; port: number; user: string; tls: TlsMode; hasSecret: boolean;
  /** Reached through this SSH bastion. */
  tunnel?: TunnelConfigDto;
  /** Trusted TLS certificate of the database (TOFU, reached directly). */
  certificate?: string;
  loginFrom?: LoginLender;
}
/** A database access as sent by the form. */
export interface DbAccessInputDto<K extends 'mysql' | 'postgres' = 'mysql' | 'postgres'> {
  kind: K; port: number; user: string; tls: TlsMode; password?: string; tunnel?: TunnelInputDto;
  loginFrom?: LoginLender;
}

/** An access as stored: secrets live in the keychain, only `hasSecret` travels. */
export type AccessConfigDto =
  | DbAccessConfigDto<'mysql'>
  | DbAccessConfigDto<'postgres'>
  | {
      kind: 'sftp'; port: number; user: string; auth: 'password' | 'key';
      privateKeyPath?: string; hasSecret: boolean;
      /** Trusted host key (TOFU), e.g. `SHA256:9f2c…`. Absent until trusted. */
      hostKey?: string;
      /** The bastion it jumps through (`ProxyJump`). */
      jump?: SftpJumpConfigDto;
    }
  | {
      kind: 'ftp'; port: number; user: string; security: FtpSecurity; hasSecret: boolean;
      /** Trusted TLS certificate (FTPS without a public CA). */
      certificate?: string;
      loginFrom?: LoginLender;
    }
  /** `folder`: where the task wizard and the file explorer of the server start. */
  | { kind: 'local'; folder?: LocalFolderDto }
  /** Docker (Containers tab, read-only; `contracts-containers.ts`). */
  | DockerAccessConfigDto
  /** MongoDB (RF-56): like a database, plus its authentication database. */
  | (Omit<DbAccessConfigDto, 'kind'> & { kind: 'mongo'; authSource: string })
  /** Redis (RF-57): optional ACL user and password; the RDB by SSH or over the network. */
  | { kind: 'redis'; port: number; user?: string; hasSecret: boolean; copy: RedisCopy; loginFrom?: LoginLender };

/** How the RDB of Redis reaches this Mac: SSH (the SFTP login of the server) or `redis-cli --rdb`. */
export type RedisCopy = 'ssh' | 'network';

/** Access as sent by the server form. A missing `password`/`passphrase` keeps the stored secret. */
export type AccessInputDto =
  | DbAccessInputDto<'mysql'>
  | DbAccessInputDto<'postgres'>
  | { kind: 'sftp'; port: number; user: string; auth: 'password'; password?: string; jump?: SftpJumpInputDto }
  | { kind: 'sftp'; port: number; user: string; auth: 'key'; privateKeyPath: string; passphrase?: string; jump?: SftpJumpInputDto }
  | { kind: 'ftp'; port: number; user: string; security: FtpSecurity; password?: string; loginFrom?: LoginLender }
  | { kind: 'local'; folder?: LocalFolderDto }
  | DockerAccessInputDto
  | (Omit<DbAccessInputDto, 'kind'> & { kind: 'mongo'; authSource?: string })
  /** `password: ''` removes the stored one; absent keeps it. */
  | { kind: 'redis'; port: number; user?: string; password?: string; copy: RedisCopy; loginFrom?: LoginLender };

export interface ServerDto extends ServerNodeDto {
  accessConfigs: AccessConfigDto[];
  /** Tasks of this server (a server with tasks can not be removed). */
  planIds: string[];
  lastCheckedAt?: string;
}

export interface ServerInputDto {
  name: string; host: string; accesses: AccessInputDto[];
  /** Server group (`null`/absent = "Sin grupo"). Editing, a change moves the server. */
  groupId?: string | null;
}

export interface TestAccessInputDto {
  serverId?: string; host: string; access: AccessInputDto;
  /** "Probar SSH": only the SSH tunnel of a database access (`TestTunnel`). */
  tunnelOnly?: boolean;
  /** The SFTP access of the form, for a tunnel that borrows its login (the mock backend). */
  sftp?: SftpLoginDto;
}

/** The SFTP login a tunnel borrows, as the form has it. */
export interface SftpLoginDto { port: number; user: string; auth: 'password' | 'key'; password?: string; privateKeyPath?: string }

export interface HostKeyDto {
  /** What the key identifies: the SSH server, the bastion of a jump/tunnel or a TLS certificate. */
  subject?: 'ssh' | 'tunnel' | 'bastion' | 'certificate';
  /** Key algorithm ("ED25519"), when the backend reports it. */
  algorithm?: string;
  fingerprint: string;         // "SHA256:…"
  /** Already trusted for this host:port. */
  trusted: boolean;
  /** A different key was trusted before (possible MITM). */
  changed: boolean;
}

/** `TestAccess` result: version, latency and (SFTP) the host key to confirm. */
export interface AccessTestResultDto {
  ok: boolean;
  latencyMs?: number;
  serverVersion?: string;      // "MySQL 8.4.3" | "OpenSSH_9.6"
  hostKey?: HostKeyDto;
  /**
   * `false`: the key was never confirmed, so the test stopped right after the handshake
   * without sending the password (TOFU, SDD §16). Trusting `hostKey` runs it again.
   */
  authenticated?: boolean;
  error?: { code: 'timeout' | 'refused' | 'auth' | 'dns' | 'tls' | 'unknown'; message: string };
}

export interface TrustHostKeyInputDto {
  serverId?: string; host: string; port: number; fingerprint: string;
  /**
   * Whose key: `sftp` (default), the tunnel of `mysql`/`postgres`/`mongo` (or, without one,
   * the certificate of the database), or `ftp` (certificate).
   */
  access?: AccessKind;
  /** The key is the bastion of the SFTP jump (`ProxyJump`), not the target. */
  jump?: boolean;
}

// --- BrowseSource (live, through the connector) ---

export interface BrowseRequestDto {
  serverId: string; access: AccessKind;
  /** Database name (→ its tables) or remote directory. Omitted = root (databases / "/"). */
  path?: string;
  /** `local` / `sftp`: the tables of this SQLite database file (ADR-007). */
  sqliteFile?: string;
}
/** Sizes and counts are absent when the server does not report them. */
export interface DatabaseEntryDto { name: string; sizeBytes?: number; tableCount?: number }
export interface TableEntryDto { name: string; sizeBytes: number; rows?: number }
export interface FileEntryDto {
  name: string; path: string; isDir: boolean; sizeBytes: number;
  /** Files below a directory (recursive). */
  fileCount?: number; modifiedAt?: string;
}
export type BrowseResultDto =
  | { kind: 'databases'; databases: DatabaseEntryDto[]; engineVersion?: string }
  | { kind: 'tables'; database: string; tables: TableEntryDto[] }
  | { kind: 'directory'; path: string; entries: FileEntryDto[] };

/** Preview of a files source with its globs (`PreviewFileSelection`, proposed). */
export interface FileSelectionRequestDto {
  serverId: string; access: AccessKind; root: string; include: string[]; exclude: string[];
  /** The ignore files of the source (SDD §6.3.2). Absent: `.arkaignore` yes, `.gitignore` no. */
  respectArkaignore?: boolean;
  respectGitignore?: boolean;
}
export interface FileSelectionPreviewDto {
  files: number; bytes: number; totalFiles: number; totalBytes: number; sample: string[];
  /** The listing stopped before the end (huge trees): the numbers are a lower bound. */
  truncated?: boolean;
  /** The ignore files found under the root, by path (SDD §6.3.2). */
  ignoreFiles?: IgnoreFileInfoDto[];
  /** What they excluded: files and bytes, and folders (not descended: their files are not counted). */
  ignoredFiles?: number;
  ignoredBytes?: number;
  ignoredDirs?: number;
  /** The excluded entries of the first levels, with the rule of each (`git check-ignore -v`). */
  ignored?: IgnoredEntryDto[];
  /** A rule or a whole ignore file that was skipped (the copy goes on). */
  ignoreWarnings?: IgnoreWarningDto[];
}

/** An ignore file of a source: its absolute path, its folder and its rules. */
export interface IgnoreFileInfoDto { path: string; dir: string; rules: number }
/** An entry an ignore file excluded: `/var/www/.arkaignore:3 · cache/`. */
export interface IgnoredEntryDto {
  /** Relative to the root. */
  path: string; isDir: boolean; sizeBytes: number;
  /** The ignore file (absolute path), its line and the rule. */
  file: string; line: number; pattern: string;
}
export interface IgnoreWarningDto { file: string; line?: number; message: string }

// --- Previews (pure computations, SDD §9.3) ---

export interface RetentionPreviewRequestDto {
  policy: RetentionPolicyDto; schedule: ScheduleDto;
  /** Editing: also evaluates the versions the task has today. */
  planId?: string;
  /** Estimated size of one version when there is no history yet. */
  versionBytes?: number;
  /** Simulated span (default 90). */
  days?: number;
}
export interface RetentionPreviewPointDto {
  at: string; bytes: number; kept: boolean;
  /** Rules that keep it (empty when deleted). */
  reasons: RetentionReason[];
  /** Why it was deleted (only when `kept = false`). */
  cause?: DeletionCause;
}
export interface RetentionPreviewDto {
  from: string; to: string;
  points: RetentionPreviewPointDto[];   // oldest first
  keptCount: number; deletedCount: number; keptBytes: number;
  /** `max_total_size` could not be met without going below `min_keep` (amber). */
  quotaExceeded: boolean;
  /** Editing: what saving would delete among today's versions. */
  current?: { deleteCount: number; freedBytes: number; keepCount: number };
}

// --- Registro (SDD §8): versions, activity, runs ---

export interface PageRequestDto { offset: number; limit: number }
export interface PageDto<T> { items: T[]; total: number; offset: number }

/** Status chip of the copies log; `pinned` = available and protected. */
export type VersionStatusFilter = 'available' | 'pinned' | 'deleted' | 'corrupt' | 'missing';

/** `ListVersions(filter, page)` — empty arrays / missing fields mean "any". Newest first. */
export interface VersionFilterDto {
  serverIds?: string[]; planIds?: string[];
  /** Server groups (`UNGROUPED` = servers without a group). */
  groupIds?: string[]; kinds?: ResourceKind[]; statuses?: VersionStatusFilter[];
  /** Inclusive lower / exclusive upper bound on `createdAt`. */
  from?: string; to?: string;
  /** Free text over task, server, file, contents and SHA-256. */
  search?: string;
}

/** `ListActivity(filter, page)` — newest first. */
export interface ActivityFilterDto {
  categories?: ActivityCategory[]; levels?: ActivityLevel[];
  serverIds?: string[]; planIds?: string[];
  /** Server groups (`UNGROUPED` = servers without a group). */
  groupIds?: string[];
  from?: string; to?: string; search?: string;
}

/** Outcome of a finished run (`ListRunOutcomes`): feeds the 12-week heatmap and the recent runs of a task. */
export interface RunOutcomeDto {
  runId: string; planId: string; serverId: string; endedAt: string;
  outcome: 'succeeded' | 'failed' | 'warnings' | 'cancelled';
  /** When it started (absent if it never left the queue) and how long it took. */
  startedAt?: string;
  durationMs?: number;
  /** What made it fail or stop. */
  error?: string;
}
export interface RunOutcomeFilterDto { from: string; serverIds?: string[]; planIds?: string[] }

export type PhaseOutcome = 'succeeded' | 'failed' | 'cancelled' | 'running' | 'skipped';
export interface RunPhaseDto {
  phase: RunPhase; startedAt: string; durationMs: number; outcome: PhaseOutcome;
  bytes?: number; items?: number;
}
export type LogLevel = 'debug' | 'info' | 'warn' | 'error';
export interface RunLogLineDto { ts: string; level: LogLevel; message: string }

/** `GetRunDetail`: phases (Gantt) and the detailed log of a run. */
export interface RunDetailDto {
  runId: string; planId: string; planName: string; serverId: string; serverName: string;
  /** Absent with the real backend (`GetRunDetail` does not return it). */
  kind?: ResourceKind;
  trigger: VersionTrigger; state: RunState; attempt: number;
  startedAt: string; endedAt?: string; durationMs: number;
  phases: RunPhaseDto[];
  versionId?: string; error?: string;
  /** `~/Library/Logs/Arka/runs/<run_id>.log` */
  logPath: string;
  log: RunLogLineDto[];
}

// --- Settings (`GetSettings`, `UpdateSettings`) ---

export interface SettingsDto {
  repositoryPath: string;
  stagingPath: string;
  /** Copies running at once in the whole app. */
  maxConcurrentRuns: number;
  /** Default limit per server, and per-server overrides (serverId → limit). */
  perServerConcurrency: number;
  serverConcurrency: Record<string, number>;
  launchAtLogin: boolean;
  /** What is notified and the webhook (RF-21). Absent with an older backend. */
  notifications?: NotificationSettingsDto;
  /** Periodic verification of the versions (RF-22). Absent with an older backend. */
  verification?: VerificationStatusDto;
  /** Retention of the detailed run logs, in days (default 90). Absent when not configurable. */
  runLogRetentionDays?: number;
  /** Global thresholds of the space watch (SDD §10.9). Absent with an older backend. */
  space?: LowSpacePolicyDto;
  /**
   * Why the login item could not be read (a managed or sandboxed system). The switch keeps
   * `launchAtLogin` and shows the reason (SDD §14.15).
   */
  launchAtLoginError?: string;
  /** Started with the session: also open the window (default: only the icon). */
  openWindowAtLogin?: boolean;
  /** macOS: when the Dock shows Arka (default: only while the window is open). */
  dockIcon?: DockIcon;
}
/** `whileWindowOpen` (default) | `always`. */
export type DockIcon = 'whileWindowOpen' | 'always';
export type SettingsPatchDto = Partial<SettingsDto>;

/** Diagnostics section of Settings (`GetDiagnostics`, proposed). */
export interface DiagnosticsDto {
  appVersion: string; build: string; os: string;
  dataDir: string; databasePath: string; logsDir: string;
  schedulerRunning: boolean; repositoryMounted: boolean; keychainAvailable: boolean;
  pendingOutbox: number; activeRuns: number; uptimeS: number;
}

// ---------------------------------------------------------------------------
// Restores (SDD §6.12, §14.9): see ./contracts-restore.
// ---------------------------------------------------------------------------
export type * from './contracts-restore';
export type * from './contracts-destinations';

// ---------------------------------------------------------------------------
// Version index (SDD §12.3): report, file tree, search, comparison and export.
// See ./contracts-index.
// ---------------------------------------------------------------------------
export type * from './contracts-index';

// ---------------------------------------------------------------------------
// Notifications, verification, RebuildCatalog and configuration XML.
// See ./contracts-ops.
// ---------------------------------------------------------------------------
export type * from './contracts-ops';
