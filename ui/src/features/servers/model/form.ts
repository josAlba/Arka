/**
 * Server form state ↔ contract DTOs. Secrets are never read back from the
 * backend: an empty password field means "keep the one in the keychain".
 */
import type {
  AccessConfigDto,
  AccessInputDto,
  FtpSecurity,
  HostKeyDto,
  RedisCopy,
  ServerDto,
  ServerInputDto,
  SftpJumpConfigDto,
  SftpJumpInputDto,
  SftpLoginDto,
  TlsMode,
  TunnelConfigDto,
  LoginLender,
  TunnelInputDto,
  VolumeRefDto,
} from '@/lib/contracts';
import { DEFAULT_DOCKER_SOCKET, type DockerVia, type MonitoringMode } from '@/lib/contracts-containers';

export type FormAccessKind = 'mysql' | 'postgres' | 'sftp' | 'ftp' | 'local' | 'docker' | 'mongo' | 'redis';
export const FORM_ACCESS_KINDS: readonly FormAccessKind[] = ['mysql', 'postgres', 'sftp', 'ftp', 'local', 'docker', 'mongo', 'redis'];

/** The Docker access (Containers tab, read-only; ADR-010). */
export interface DockerForm {
  /** Its own SSH login, the SFTP credentials, or the Docker of this Mac. */
  via: DockerVia;
  socket: string;
  monitoring: MonitoringMode;
}

/** How a database access is reached (SDD §6.2): directly, through the server itself or a bastion. */
export type TunnelMode = 'none' | 'server' | 'bastion';

/** The SSH tunnel of a database access (MySQL / PostgreSQL). */
export interface TunnelForm {
  mode: TunnelMode;
  /** The bastion (`mode: 'bastion'`). */
  host: string;
  /** The database host as seen from the SSH host ('' = the default: 127.0.0.1 through the server). */
  dbHost: string;
  /** Log in with the SFTP access of the server (`mode: 'server'` only). */
  useSftp: boolean;
  port: number;
  user: string;
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  /** A tunnel secret is already stored (edit mode). */
  hasSecret: boolean;
  /** Trusted host key of the SSH host (TOFU), if any. */
  hostKey?: string;
}

/** The tunnel is on (through the server itself or a bastion). */
export function tunnelOn(t: TunnelForm): boolean {
  return t.mode !== 'none';
}

/** Whether the tunnel borrows the SFTP login (only through the server itself). */
export function usesSftpLogin(t: TunnelForm): boolean {
  return t.mode === 'server' && t.useSftp;
}

/** The bastion an SFTP access jumps through (`ProxyJump`, SDD §6.2). */
export interface JumpForm {
  /** "Saltar por un bastión" (off: the SFTP access is direct). */
  enabled: boolean;
  host: string;
  port: number;
  user: string;
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  /** A jump secret is already stored (edit mode). */
  hasSecret: boolean;
  /** Trusted host key of the bastion (TOFU), if any. */
  hostKey?: string;
}

export function emptyJump(): JumpForm {
  return {
    enabled: false,
    host: '',
    port: 22,
    user: '',
    auth: 'key',
    password: '',
    privateKeyPath: '~/.ssh/id_ed25519',
    passphrase: '',
    hasSecret: false,
  };
}

export interface AccessForm {
  kind: FormAccessKind;
  port: number;
  user: string;
  tls: TlsMode;
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  /** A secret is already stored in the keychain (edit mode). */
  hasSecret: boolean;
  /** Trusted SSH host key (SFTP, Docker) or TLS certificate (FTPS), if any. */
  hostKey?: string;
  /** Databases reached directly: the pinned TLS certificate (TOFU), if any. */
  certificate?: string;
  /** FTP only. */
  ftpSecurity: FtpSecurity;
  /** MySQL / PostgreSQL only. */
  tunnel: TunnelForm;
  /** SFTP only: the bastion it jumps through. */
  jump: JumpForm;
  /** Docker only (its own SSH login uses `port`, `user`, `auth`… above). */
  docker: DockerForm;
  /** MongoDB only: `--authenticationDatabase`. */
  authSource: string;
  /** Redis only: how the RDB is copied. */
  redisCopy: RedisCopy;
  /** Redis only: remove the stored password (Redis without `requirepass`). */
  clearPassword: boolean;
  /**
   * Databases, FTP and Redis: log in with the user and password of this access of the server
   * (SDD §6.2, «Usar el usuario y la contraseña de SFTP»), or `null` for their own.
   */
  loginFrom: LoginLender | null;
  /** Local only: the folder the server starts at ('' = none). */
  folder: string;
  /** Local only: the removable volume of `folder`, as `LocateVolume` found it. */
  folderVolume: VolumeRefDto | null;
}

export interface ServerForm {
  name: string;
  host: string;
  accesses: AccessForm[];
  /** Server group (`null` = "Sin grupo"). */
  groupId?: string | null;
}

export const DEFAULT_PORT: Record<FormAccessKind, number> = {
  mysql: 3306,
  postgres: 5432,
  sftp: 22,
  ftp: 21,
  local: 0,
  docker: 22,
  mongo: 27017,
  redis: 6379,
};

/** Database accesses can go through an SSH tunnel (MySQL, PostgreSQL and MongoDB). */
export function isDatabase(kind: FormAccessKind): kind is 'mysql' | 'postgres' | 'mongo' {
  return kind === 'mysql' || kind === 'postgres' || kind === 'mongo';
}

/** The port that goes with an FTP security (21, or 990 for implicit TLS), if the user kept the default. */
export function ftpPortFor(security: FtpSecurity, current: number): number {
  if (current !== 21 && current !== 990) return current;
  return security === 'implicitTls' ? 990 : 21;
}

export function emptyTunnel(): TunnelForm {
  return {
    mode: 'none',
    host: '',
    dbHost: '',
    useSftp: true,
    port: 22,
    user: '',
    auth: 'key',
    password: '',
    privateKeyPath: '~/.ssh/id_ed25519',
    passphrase: '',
    hasSecret: false,
  };
}

/**
 * Turning the tunnel on (SDD §14.4): through the server itself by default, borrowing the SFTP
 * login when the server has one; its own login otherwise (port 22, `~/.ssh/id_ed25519`).
 */
export function withTunnelMode(t: TunnelForm, mode: TunnelMode, hasSftp: boolean): TunnelForm {
  if (mode === t.mode) return t;
  const firstTime = t.mode === 'none' && !t.user && !t.host;
  return {
    ...t,
    mode,
    useSftp: mode === 'server' ? (firstTime ? hasSftp : t.useSftp && hasSftp) : false,
  };
}

export function emptyDocker(): DockerForm {
  return { via: 'sftp', socket: DEFAULT_DOCKER_SOCKET, monitoring: 'onDemand' };
}

export function emptyAccess(kind: FormAccessKind): AccessForm {
  return {
    kind,
    port: DEFAULT_PORT[kind],
    user: '',
    tls: 'preferred',
    auth: 'key',
    password: '',
    privateKeyPath: kind === 'sftp' || kind === 'docker' ? '~/.ssh/id_ed25519' : '',
    passphrase: '',
    hasSecret: false,
    ftpSecurity: 'explicitTls',
    tunnel: emptyTunnel(),
    jump: emptyJump(),
    docker: emptyDocker(),
    authSource: 'admin',
    redisCopy: 'ssh',
    clearPassword: false,
    folder: '',
    folderVolume: null,
    loginFrom: null,
    ...(kind === 'mongo' ? { tls: 'disabled' as const } : {}),
  };
}

export function emptyServerForm(): ServerForm {
  return { name: '', host: '', accesses: [] };
}

function tunnelFromConfig(t: TunnelConfigDto | undefined): TunnelForm {
  if (!t) return emptyTunnel();
  const sftp = t.credentials === 'sftp';
  const server = t.via === 'server';
  return {
    ...emptyTunnel(),
    mode: server ? 'server' : 'bastion',
    host: server ? '' : t.host,
    // The default is shown as a placeholder, not as a value.
    dbHost: server && t.dbHost === '127.0.0.1' ? '' : t.dbHost,
    useSftp: sftp,
    // With the SFTP login, the fields keep their defaults: they are not the tunnel's own.
    ...(sftp
      ? {}
      : {
          port: t.port,
          user: t.user,
          auth: t.auth,
          privateKeyPath: t.privateKeyPath ?? '',
          // A password is mandatory; a key passphrase is optional (unknown).
          hasSecret: t.auth === 'password',
        }),
    ...(t.hostKey ? { hostKey: t.hostKey } : {}),
  };
}

function jumpFromConfig(j: SftpJumpConfigDto | undefined): JumpForm {
  if (!j) return emptyJump();
  return {
    ...emptyJump(),
    enabled: true,
    host: j.host,
    port: j.port,
    user: j.user,
    auth: j.auth,
    privateKeyPath: j.privateKeyPath ?? '',
    // A password is mandatory; a key passphrase is optional (unknown).
    hasSecret: j.auth === 'password',
    ...(j.hostKey ? { hostKey: j.hostKey } : {}),
  };
}

/** A borrowed login has no password of its own: turning it off asks for one. */
function ownSecret(hasSecret: boolean, loginFrom: LoginLender | undefined): Pick<AccessForm, 'hasSecret' | 'loginFrom'> {
  return { hasSecret: loginFrom ? false : hasSecret, loginFrom: loginFrom ?? null };
}

/** The kinds that can borrow the user and password of another access (SDD §6.2). */
export function canBorrowLogin(kind: FormAccessKind): boolean {
  return kind === 'mysql' || kind === 'postgres' || kind === 'mongo' || kind === 'redis' || kind === 'ftp';
}

/**
 * The access whose user and password `kind` can use: SFTP with a password, else FTP (not for
 * FTP itself). `null` if the form has none.
 */
export function loginLender(form: Pick<ServerForm, 'accesses'>, kind: FormAccessKind): AccessForm | null {
  if (!canBorrowLogin(kind)) return null;
  const sftp = form.accesses.find((a) => a.kind === 'sftp' && a.auth === 'password');
  if (sftp) return sftp;
  return kind === 'ftp' ? null : (form.accesses.find((a) => a.kind === 'ftp' && !a.loginFrom) ?? null);
}

/** The access `a` borrows its login from, if it does and it is in the form. */
export function lenderOf(form: Pick<ServerForm, 'accesses'>, a: AccessForm): AccessForm | null {
  return a.loginFrom ? (form.accesses.find((x) => x.kind === a.loginFrom) ?? null) : null;
}

export function accessFromConfig(c: AccessConfigDto): AccessForm {
  const base = emptyAccess(c.kind);
  switch (c.kind) {
    case 'local':
      return { ...base, folder: c.folder?.path ?? '', folderVolume: c.folder?.volume ?? null };
    case 'mysql':
    case 'postgres':
      return {
        ...base,
        port: c.port,
        user: c.user,
        tls: c.tls,
        ...ownSecret(c.hasSecret, c.loginFrom),
        tunnel: tunnelFromConfig(c.tunnel),
        ...(c.certificate ? { certificate: c.certificate } : {}),
      };
    case 'mongo':
      return {
        ...base,
        port: c.port,
        user: c.user,
        tls: c.tls === 'preferred' ? 'disabled' : c.tls,
        ...ownSecret(c.hasSecret, c.loginFrom),
        tunnel: tunnelFromConfig(c.tunnel),
        authSource: c.authSource,
        ...(c.certificate ? { certificate: c.certificate } : {}),
      };
    case 'redis':
      return { ...base, port: c.port, user: c.user ?? '', ...ownSecret(c.hasSecret, c.loginFrom), redisCopy: c.copy };
    case 'ftp':
      return {
        ...base,
        port: c.port,
        user: c.user,
        ftpSecurity: c.security,
        ...ownSecret(c.hasSecret, c.loginFrom),
        ...(c.certificate ? { hostKey: c.certificate } : {}),
      };
    case 'sftp':
      return {
        ...base,
        port: c.port,
        user: c.user,
        auth: c.auth,
        privateKeyPath: c.privateKeyPath ?? '',
        hasSecret: c.hasSecret,
        ...(c.hostKey ? { hostKey: c.hostKey } : {}),
        jump: jumpFromConfig(c.jump),
      };
    case 'docker':
      return {
        ...base,
        port: c.port ?? 22,
        user: c.user ?? '',
        auth: c.auth ?? 'key',
        privateKeyPath: c.privateKeyPath ?? base.privateKeyPath,
        hasSecret: c.hasSecret,
        ...(c.hostKey ? { hostKey: c.hostKey } : {}),
        docker: { via: c.via, socket: c.socket, monitoring: c.monitoring },
      };
  }
}

export function formFromServer(server: ServerDto): ServerForm {
  return {
    name: server.name,
    host: server.host,
    groupId: server.groupId ?? null,
    accesses: server.accessConfigs.map(accessFromConfig),
  };
}

export function toTunnelInput(t: TunnelForm): TunnelInputDto | undefined {
  if (t.mode === 'none') return undefined;
  const where = {
    via: t.mode,
    ...(t.mode === 'bastion' ? { host: t.host.trim() } : {}),
    ...(t.dbHost.trim() ? { dbHost: t.dbHost.trim() } : {}),
  };
  if (usesSftpLogin(t)) return { ...where, credentials: 'sftp' };
  const login = { ...where, credentials: 'own' as const, port: t.port, user: t.user.trim() };
  if (t.auth === 'password') return { ...login, auth: 'password', ...(t.password ? { password: t.password } : {}) };
  return { ...login, auth: 'key', privateKeyPath: t.privateKeyPath.trim(), ...(t.passphrase ? { passphrase: t.passphrase } : {}) };
}

/** The SFTP jump as sent by the form (`undefined`: the access is direct). */
export function toJumpInput(j: JumpForm): SftpJumpInputDto | undefined {
  if (!j.enabled) return undefined;
  const login = { host: j.host.trim(), port: j.port, user: j.user.trim() };
  if (j.auth === 'password') return { ...login, auth: 'password', ...(j.password ? { password: j.password } : {}) };
  return { ...login, auth: 'key', privateKeyPath: j.privateKeyPath.trim(), ...(j.passphrase ? { passphrase: j.passphrase } : {}) };
}

/**
 * Form → `AccessInputDto`. Empty secrets are omitted (keep the stored one). With a borrowed
 * login (`lender`), the user is the lender's and no password travels.
 */
export function toAccessInput(form: AccessForm, lender?: AccessForm | null): AccessInputDto {
  const a = form.loginFrom && lender ? { ...form, user: lender.user, password: '', clearPassword: false } : form;
  const shared = form.loginFrom && lender ? { loginFrom: form.loginFrom } : {};
  if (a.kind === 'local') {
    const path = a.folder.trim();
    return path ? { kind: 'local', folder: { path, ...(a.folderVolume ? { volume: { ...a.folderVolume } } : {}) } } : { kind: 'local' };
  }
  if (a.kind === 'docker') {
    const base = { kind: 'docker' as const, socket: a.docker.socket.trim() || DEFAULT_DOCKER_SOCKET, monitoring: a.docker.monitoring };
    if (a.docker.via !== 'ssh') return { ...base, via: a.docker.via };
    const login = { ...base, via: 'ssh' as const, port: a.port, user: a.user.trim() };
    if (a.auth === 'password') return { ...login, auth: 'password', ...(a.password ? { password: a.password } : {}) };
    return { ...login, auth: 'key', privateKeyPath: a.privateKeyPath.trim(), ...(a.passphrase ? { passphrase: a.passphrase } : {}) };
  }
  const user = a.user.trim();
  const password = a.password ? { password: a.password } : {};
  if (a.kind === 'mysql' || a.kind === 'postgres') {
    const tunnel = toTunnelInput(a.tunnel);
    return { kind: a.kind, port: a.port, user, tls: a.tls, ...password, ...(tunnel ? { tunnel } : {}), ...shared };
  }
  if (a.kind === 'mongo') {
    const tunnel = toTunnelInput(a.tunnel);
    const authSource = a.authSource.trim();
    return {
      kind: 'mongo',
      port: a.port,
      user,
      tls: a.tls,
      ...password,
      ...(tunnel ? { tunnel } : {}),
      ...(authSource ? { authSource } : {}),
      ...shared,
    };
  }
  if (a.kind === 'redis') {
    return {
      kind: 'redis',
      port: a.port,
      ...(user ? { user } : {}),
      // `''` removes the stored password; absent keeps it.
      ...(a.clearPassword ? { password: '' } : password),
      copy: a.redisCopy,
      ...shared,
    };
  }
  if (a.kind === 'ftp') return { kind: 'ftp', port: a.port, user, security: a.ftpSecurity, ...password, ...shared };
  const jump = toJumpInput(a.jump);
  if (a.auth === 'password') {
    return { kind: 'sftp', port: a.port, user, auth: 'password', ...password, ...(jump ? { jump } : {}) };
  }
  return {
    kind: 'sftp',
    port: a.port,
    user,
    auth: 'key',
    privateKeyPath: a.privateKeyPath.trim(),
    ...(a.passphrase ? { passphrase: a.passphrase } : {}),
    ...(jump ? { jump } : {}),
  };
}

/**
 * Only accesses of this computer (Local, the Docker of this Mac): the host is optional and an
 * empty one is `localhost` (SDD §6.2).
 */
export function hostIsOptional(form: Pick<ServerForm, 'accesses'>): boolean {
  return form.accesses.length > 0 && form.accesses.every((a) => a.kind === 'local' || (a.kind === 'docker' && a.docker.via === 'local'));
}

export function toServerInput(form: ServerForm): ServerInputDto {
  const host = form.host.trim();
  return {
    name: form.name.trim(),
    host: host || (hostIsOptional(form) ? 'localhost' : ''),
    accesses: form.accesses.map((a) => toAccessInput(a, lenderOf(form, a))),
    ...(form.groupId !== undefined ? { groupId: form.groupId } : {}),
  };
}

/** The SFTP login of the form, for a database tunnel that borrows it. */
export function sftpLoginOf(form: ServerForm): SftpLoginDto | undefined {
  const a = form.accesses.find((x) => x.kind === 'sftp');
  if (!a) return undefined;
  return {
    port: a.port,
    user: a.user.trim(),
    auth: a.auth,
    ...(a.password ? { password: a.password } : {}),
    ...(a.auth === 'key' ? { privateKeyPath: a.privateKeyPath.trim() } : {}),
  };
}

/** Kinds that can still be added (one access per protocol). */
export function addableKinds(form: ServerForm): FormAccessKind[] {
  return FORM_ACCESS_KINDS.filter((k) => !form.accesses.some((a) => a.kind === k));
}

/** What a trusted key identifies (`HostKeyDto.subject`). */
export type HostKeySubject = NonNullable<HostKeyDto['subject']>;

/**
 * Where the key a test reports belongs: the SFTP host key, the bastion of a database tunnel,
 * the TLS certificate of a database reached directly or the FTPS certificate. `subject` is
 * what the test said the key identifies.
 */
export function withTrustedKey(a: AccessForm, fingerprint: string, subject?: HostKeySubject): Partial<AccessForm> {
  if (isDatabase(a.kind)) {
    const certificate = subject === 'certificate' || (subject === undefined && !tunnelOn(a.tunnel));
    return certificate ? { certificate: fingerprint } : { tunnel: { ...a.tunnel, hostKey: fingerprint } };
  }
  if (a.kind === 'sftp' && subject === 'bastion') {
    return { jump: { ...a.jump, hostKey: fingerprint } };
  }
  // (A tunnel with the SFTP login trusts the key of the SFTP access: the backend stores it there.)
  return { hostKey: fingerprint };
}
