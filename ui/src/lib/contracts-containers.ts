/**
 * Contract of the Containers tab (SDD §6.8–6.9, §9.3, §14.8, §15; ADR-010): the Docker
 * access of a server, the container map, the user groups and the telemetry. Everything is
 * read-only on the servers: there is no command that acts on a container.
 */
import type { DockerVolumeDto, IconRef as IconRefDto, IdentityColor, IdentityDto } from './contracts';
import type { Unsubscribe } from './ipc';

// --- The Docker access of a server ---------------------------------------------------------

/** `off` (no connection), `onDemand` (only while looking, the default) or `always`. */
export type MonitoringMode = 'off' | 'onDemand' | 'always';
export const MONITORING_MODES: readonly MonitoringMode[] = ['off', 'onDemand', 'always'];

/** Its own SSH login, the SFTP credentials of the server, or the Docker of this Mac. */
export type DockerVia = 'ssh' | 'sftp' | 'local';

export const DEFAULT_DOCKER_SOCKET = '/var/run/docker.sock';

/** The Docker access as stored (secrets live in the keychain). */
export interface DockerAccessConfigDto {
  kind: 'docker';
  via: DockerVia;
  socket: string;
  monitoring: MonitoringMode;
  /** Only with `via: 'ssh'`. */
  port?: number;
  user?: string;
  auth?: 'password' | 'key';
  privateKeyPath?: string;
  hasSecret: boolean;
  /** Trusted SSH host key (own login). */
  hostKey?: string;
}

interface DockerInputBase {
  kind: 'docker';
  /** Default `/var/run/docker.sock`. */
  socket?: string;
  /** Absent: keep the stored mode (`onDemand` when new). */
  monitoring?: MonitoringMode;
}

/** The Docker access as sent by the form. A missing secret keeps the stored one. */
export type DockerAccessInputDto =
  | (DockerInputBase & { via: 'sftp' })
  | (DockerInputBase & { via: 'local' })
  | (DockerInputBase & { via: 'ssh'; port: number; user: string; auth: 'password'; password?: string })
  | (DockerInputBase & { via: 'ssh'; port: number; user: string; auth: 'key'; privateKeyPath: string; passphrase?: string });

// --- States --------------------------------------------------------------------------------

export type ContainerState = 'created' | 'running' | 'paused' | 'restarting' | 'exited' | 'dead';
export type ContainerHealth = 'none' | 'starting' | 'healthy' | 'unhealthy';
/** What the tab draws (SDD §14.8), computed by the backend. */
export type ContainerStatus = 'running' | 'starting' | 'degraded' | 'failed' | 'stopped' | 'paused' | 'noData';
/** Priority of a folded line: failed > degraded > starting > running > paused > stopped > no data. */
export const STATUS_PRIORITY: readonly ContainerStatus[] = ['failed', 'degraded', 'starting', 'running', 'paused', 'stopped', 'noData'];
export type Reachability = 'unknown' | 'reachable' | 'unreachable';
export type UnreachableKind =
  | 'credentials'
  | 'hostKey'
  | 'socketPermission'
  | 'dockerStopped'
  | 'forwardingForbidden'
  | 'network'
  | 'api';
export type ConnectionStatus = 'off' | 'connecting' | 'live' | 'idle' | 'unreachable';

// --- GetContainerMap -----------------------------------------------------------------------

export interface ContainerServerDto {
  id: string;
  name: string;
  host: string;
  health: 'online' | 'degraded' | 'offline' | 'unknown';
  identity: IdentityDto;
  monitoring: MonitoringMode;
  via: DockerVia;
  reachability: Reachability;
  engineVersion?: string;
  unreachableReason?: UnreachableKind;
  unreachableDetail?: string;
  unreachableSince?: string;
  /** Last saved observation ("último inventario: hace 3 d"). */
  observedAt?: string;
  containerCount: number;
  runningCount: number;
  status: ContainerStatus;
  /** Degraded or failed containers (badge of the schematic). */
  problemCount: number;
  /** Live data: monitoring active, not paused, Docker reachable, server online. */
  live: boolean;
}

export interface ContainerDto {
  serverId: string;
  id: string;
  name: string;
  image: string;
  project?: string;
  service?: string;
  state: ContainerState;
  exitCode?: number;
  oomKilled: boolean;
  health: ContainerHealth;
  status: ContainerStatus;
  /** Restarts within the last 10 minutes. */
  restarts: number;
  restartLoop: boolean;
  startedAt?: string;
  /** `8080→80/tcp`. */
  ports: string[];
  changedAt: string;
  groupId?: string;
  membership?: 'exact' | 'pattern';
}

/** A rule of a group. Never a Docker id (it changes when a container is recreated). */
export type SelectorDto =
  | { kind: 'container'; serverId: string; name: string }
  | { kind: 'composeService'; serverId: string; project: string; service: string }
  | { kind: 'composeProject'; serverId: string; project: string }
  | { kind: 'pattern'; serverId?: string | null; name?: string | null; image?: string | null };

export interface ContainerGroupDto {
  id: string;
  name: string;
  color: IdentityColor;
  hue: number;
  icon?: IconRefDto;
  position: number;
  selectors: SelectorDto[];
  /** Index of the rules that match nothing now ("sin coincidencias"). */
  unmatchedSelectors: number[];
  containerCount: number;
  runningCount: number;
  status: ContainerStatus;
}

export interface ContainerMapDto {
  /** The global pause. */
  paused: boolean;
  servers: ContainerServerDto[];
  groups: ContainerGroupDto[];
  containers: ContainerDto[];
}

/** What the UI drags: one container or a whole compose project. */
export type ContainerTargetDto =
  | { kind: 'container'; serverId: string; name: string }
  | { kind: 'project'; serverId: string; project: string };

export interface ContainerRefDto {
  serverId: string;
  serverName: string;
  name: string;
  image: string;
  groupId?: string;
}

export interface MembershipPreviewDto {
  members: ContainerRefDto[];
  entering: ContainerRefDto[];
  leaving: ContainerRefDto[];
  /** Match a rule, but an earlier group keeps them. */
  shadowed: ContainerRefDto[];
  unmatchedSelectors: number[];
}

export interface MoveOutcomeDto {
  /** An earlier group whose pattern keeps the container. */
  shadowedBy?: { groupId: string; groupName: string; pattern: string };
}

// --- GetContainerDetail --------------------------------------------------------------------

export interface ContainerDetailDto {
  container: ContainerDto;
  /** Absent with monitoring off or paused (no connection), or when the engine failed. */
  live?: {
    ports: string[];
    mounts: { kind: string; source: string; destination: string; readOnly: boolean }[];
    networks: string[];
    labels: { key: string; value: string }[];
    healthcheck?: {
      status: ContainerHealth;
      failingStreak: number;
      lastOutput?: string;
      lastExitCode?: number;
      lastCheckAt?: string;
    };
    restartCount: number;
    command?: string;
    createdAt?: string;
  };
  liveError?: string;
  history: { ts: string; level: 'info' | 'warn' | 'error'; message: string }[];
  /** Backup tasks that dump a database of this container (RF-33): stopping it warns. */
  backupPlans: ContainerBackupPlanRefDto[];
  /** Database engine guessed from the image (`mysql`, `mariadb`, `postgres`): "Crear tarea de copia". */
  dbEngine?: ContainerDbEngine;
  /** Actions (restart, stop, start, logs) are possible: monitoring on and not paused. */
  actionsAvailable: boolean;
}

// --- Actions (phase 3, RF-32) --------------------------------------------------------------

/** What an action does to a container. Always confirmed with the container name. */
export type ContainerAction = 'start' | 'stop' | 'restart';
export const CONTAINER_ACTIONS: readonly ContainerAction[] = ['start', 'stop', 'restart'];

/** `RunContainerAction`: `alreadyInState` when the engine had nothing to do (HTTP 304). */
export interface ContainerActionResultDto {
  outcome: 'done' | 'alreadyInState';
}

/** A backup task of a database inside a container. */
export interface ContainerBackupPlanRefDto {
  planId: string;
  name: string;
  database: string;
}

/** Options of `OpenContainerLogs`. */
export interface ContainerLogsOptions {
  /** Last lines (1–5000). */
  tail: number;
  /** Keep streaming new lines until closed. */
  follow: boolean;
  timestamps: boolean;
}

/** One chunk of logs (lossy UTF-8; stdout or stderr). Never stored nor logged. */
export interface ContainerLogChunk {
  stream: 'stdout' | 'stderr';
  text: string;
}

/** Sent once when the stream ends. */
export interface ContainerLogsEndDto {
  reason: 'finished' | 'closed' | 'error';
  message?: string;
}

/** An open log stream. */
export interface ContainerLogsHandle {
  logsId: string;
  close(): Promise<void>;
}

// --- Metrics history (phase 3) -----------------------------------------------------------

/** 24 h of 1-minute points, or 7 / 30 days of 1-hour points. */
export type MetricsHistoryRange = '24h' | '7d' | '30d';
export const METRICS_HISTORY_RANGES: readonly MetricsHistoryRange[] = ['24h', '7d', '30d'];

/** One aggregated point (averages and maxima of the samples of its minute or hour). */
export interface MetricsPointDto {
  at: string;
  samples: number;
  cpuAvg: number;
  cpuMax: number;
  memoryAvg: number;
  memoryMax: number;
  memoryLimit?: number;
  netRxBps: number;
  netTxBps: number;
  blockReadBps: number;
  blockWriteBps: number;
}

export interface MetricsHistoryDto {
  range: MetricsHistoryRange;
  resolution: 'minute' | 'hour';
  /** Oldest first. Gaps (nobody watching, `onDemand`) have no points. */
  points: MetricsPointDto[];
}

// --- Backups from database containers (phase 3, RF-33) -------------------------------------

export type ContainerDbEngine = 'mysql' | 'postgres';

/** A database seen through `docker exec` (`ListContainerDatabases`). */
export interface ContainerDatabaseDto {
  name: string;
  sizeBytes?: number;
}

// --- Telemetry -----------------------------------------------------------------------------

export interface ContainerMetricsDto {
  id: string;
  cpuPercent: number;
  memoryBytes: number;
  memoryLimitBytes?: number;
  netRxBps: number;
  netTxBps: number;
  blockReadBps: number;
  blockWriteBps: number;
}

/** `containers://metrics`: one per watched server, ≤ 1 every 2 s. */
export interface ContainerMetricsEvent {
  serverId: string;
  sampledAt: string;
  containers: ContainerMetricsDto[];
}

/** `containers://connection`. */
export interface ContainerConnectionEvent {
  serverId: string;
  status: ConnectionStatus;
  reason?: UnreachableKind;
  intervalMs?: number;
  engine?: { version: string; cpus: number; memoryBytes: number; viaCli: boolean };
}

/** The last 10 minutes of one container. */
export interface MetricsSeriesDto {
  id: string;
  sampledAt: string[];
  samples: ContainerMetricsDto[];
}

// --- Port --------------------------------------------------------------------------------

export interface ContainersBackend {
  /** `GetContainerMap` — also the badge of the schematic (never opens a connection). */
  getContainerMap(): Promise<ContainerMapDto>;
  /** `PreviewGroupMembership` — the rule editor (`groupId: null` = a new group). */
  previewGroupMembership(groupId: string | null, selectors: SelectorDto[]): Promise<MembershipPreviewDto>;
  /** `GetContainerDetail` — the side panel. */
  getContainerDetail(serverId: string, containerId: string): Promise<ContainerDetailDto>;
  /** `CreateContainerGroup` — resolves with its id. */
  createContainerGroup(name: string, color?: IdentityColor, icon?: IconRefDto): Promise<string>;
  renameContainerGroup(groupId: string, name: string): Promise<void>;
  changeContainerGroupAppearance(groupId: string, color: IdentityColor, icon?: IconRefDto): Promise<void>;
  reorderContainerGroups(groupIds: string[]): Promise<void>;
  setContainerGroupSelectors(groupId: string, selectors: SelectorDto[]): Promise<void>;
  /** `MoveContainerToGroup` (`null` = "Sin grupo"). */
  moveContainerToGroup(target: ContainerTargetDto, groupId: string | null): Promise<MoveOutcomeDto>;
  deleteContainerGroup(groupId: string): Promise<void>;
  /** `SetContainerMonitoring` — the switch of a server. */
  setContainerMonitoring(serverId: string, mode: MonitoringMode): Promise<void>;
  /** `PauseContainerMonitoring` / `ResumeContainerMonitoring`. */
  setContainerMonitoringPaused(paused: boolean): Promise<void>;
  /** The servers the UI is looking at (not a domain command; it only sets the cadence). */
  setContainerWatch(serverIds: string[]): Promise<void>;
  /** The last 10 minutes of the containers of a server (sparklines of the panel). */
  getContainerMetrics(serverId: string): Promise<MetricsSeriesDto[]>;
  onContainerMetrics(listener: (event: ContainerMetricsEvent) => void): Unsubscribe;
  onContainerConnection(listener: (event: ContainerConnectionEvent) => void): Unsubscribe;
  /** `RunContainerAction` — `confirmation` is the container name the user confirmed. */
  runContainerAction(serverId: string, containerId: string, action: ContainerAction, confirmation: string): Promise<ContainerActionResultDto>;
  /** `OpenContainerLogs` — streams chunks until `follow` ends, the handle closes or it fails. */
  openContainerLogs(
    serverId: string,
    containerId: string,
    options: ContainerLogsOptions,
    onChunk: (chunk: ContainerLogChunk) => void,
    onEnd: (end: ContainerLogsEndDto) => void,
  ): Promise<ContainerLogsHandle>;
  /** `GetContainerMetricsHistory` — by container name (it survives recreations). */
  getContainerMetricsHistory(serverId: string, containerName: string, range: MetricsHistoryRange): Promise<MetricsHistoryDto>;
  /** `ListContainerDatabases` — tests the credentials through `docker exec` (nothing stored). */
  listContainerDatabases(serverId: string, containerName: string, engine: ContainerDbEngine, user: string, password: string): Promise<ContainerDatabaseDto[]>;
  /** `SetContainerDbCredentials` — the password goes to the keychain (never the container's env). */
  setContainerDbCredentials(serverId: string, containerName: string, user: string, password: string): Promise<void>;
  /** `ListDockerVolumes` (RF-58) — the volumes of the Docker engine of a server and their users. */
  listDockerVolumes(serverId: string): Promise<DockerVolumeDto[]>;
}
