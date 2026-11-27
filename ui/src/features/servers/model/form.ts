/**
 * Server form state ↔ contract DTOs. Secrets are never read back from the
 * backend: an empty password field means "keep the one in the keychain".
 */
import type {
  AccessConfigDto,
  AccessInputDto,
  FtpSecurity,
  ServerDto,
  ServerInputDto,
  TlsMode,
  TunnelConfigDto,
  TunnelInputDto,
} from '@/lib/contracts';
import { DEFAULT_DOCKER_SOCKET, type DockerVia, type MonitoringMode } from '@/lib/contracts-containers';

export type FormAccessKind = 'mysql' | 'postgres' | 'sftp' | 'ftp' | 'local' | 'docker';
export const FORM_ACCESS_KINDS: readonly FormAccessKind[] = ['mysql', 'postgres', 'sftp', 'ftp', 'local', 'docker'];

/** The Docker access (Containers tab, read-only; ADR-010). */
export interface DockerForm {
  /** Its own SSH login, the SFTP credentials, or the Docker of this Mac. */
  via: DockerVia;
  socket: string;
  monitoring: MonitoringMode;
}

/** The SSH tunnel of a database access (MySQL / PostgreSQL). */
export interface TunnelForm {
  enabled: boolean;
  host: string;
  port: number;
  user: string;
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  /** A tunnel secret is already stored (edit mode). */
  hasSecret: boolean;
  /** Trusted host key of the bastion (TOFU), if any. */
  hostKey?: string;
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
  /** Trusted SSH host key (SFTP) or TLS certificate (FTPS), if any. */
  hostKey?: string;
  /** FTP only. */
  ftpSecurity: FtpSecurity;
  /** MySQL / PostgreSQL only. */
  tunnel: TunnelForm;
  /** Docker only (its own SSH login uses `port`, `user`, `auth`… above). */
  docker: DockerForm;
}

export interface ServerForm {
  name: string;
  host: string;
  accesses: AccessForm[];
  /** Server group (`null` = "Sin grupo"). */
  groupId?: string | null;
}

export const DEFAULT_PORT: Record<FormAccessKind, number> = { mysql: 3306, postgres: 5432, sftp: 22, ftp: 21, local: 0, docker: 22 };

/** Database accesses can go through an SSH tunnel. */
export function isDatabase(kind: FormAccessKind): kind is 'mysql' | 'postgres' {
  return kind === 'mysql' || kind === 'postgres';
}

/** The port that goes with an FTP security (21, or 990 for implicit TLS), if the user kept the default. */
export function ftpPortFor(security: FtpSecurity, current: number): number {
  if (current !== 21 && current !== 990) return current;
  return security === 'implicitTls' ? 990 : 21;
}

export function emptyTunnel(): TunnelForm {
  return { enabled: false, host: '', port: 22, user: '', auth: 'key', password: '', privateKeyPath: '~/.ssh/id_ed25519', passphrase: '', hasSecret: false };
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
    docker: emptyDocker(),
  };
}

export function emptyServerForm(): ServerForm {
  return { name: '', host: '', accesses: [] };
}

function tunnelFromConfig(t: TunnelConfigDto | undefined): TunnelForm {
  if (!t) return emptyTunnel();
  return {
    ...emptyTunnel(),
    enabled: true,
    host: t.host,
    port: t.port,
    user: t.user,
    auth: t.auth,
    privateKeyPath: t.privateKeyPath ?? '',
    // A password is mandatory; a key passphrase is optional (unknown).
    hasSecret: t.auth === 'password',
    ...(t.hostKey ? { hostKey: t.hostKey } : {}),
  };
}

export function accessFromConfig(c: AccessConfigDto): AccessForm {
  const base = emptyAccess(c.kind);
  switch (c.kind) {
    case 'local':
      return base;
    case 'mysql':
    case 'postgres':
      return { ...base, port: c.port, user: c.user, tls: c.tls, hasSecret: c.hasSecret, tunnel: tunnelFromConfig(c.tunnel) };
    case 'ftp':
      return {
        ...base,
        port: c.port,
        user: c.user,
        ftpSecurity: c.security,
        hasSecret: c.hasSecret,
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

function toTunnelInput(t: TunnelForm): TunnelInputDto | undefined {
  if (!t.enabled) return undefined;
  const base = { host: t.host.trim(), port: t.port, user: t.user.trim() };
  if (t.auth === 'password') return { ...base, auth: 'password', ...(t.password ? { password: t.password } : {}) };
  return { ...base, auth: 'key', privateKeyPath: t.privateKeyPath.trim(), ...(t.passphrase ? { passphrase: t.passphrase } : {}) };
}

/** Form → `AccessInputDto`. Empty secrets are omitted (keep the stored one). */
export function toAccessInput(a: AccessForm): AccessInputDto {
  if (a.kind === 'local') return { kind: 'local' };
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
    return { kind: a.kind, port: a.port, user, tls: a.tls, ...password, ...(tunnel ? { tunnel } : {}) };
  }
  if (a.kind === 'ftp') return { kind: 'ftp', port: a.port, user, security: a.ftpSecurity, ...password };
  if (a.auth === 'password') {
    return { kind: 'sftp', port: a.port, user, auth: 'password', ...password };
  }
  return {
    kind: 'sftp',
    port: a.port,
    user,
    auth: 'key',
    privateKeyPath: a.privateKeyPath.trim(),
    ...(a.passphrase ? { passphrase: a.passphrase } : {}),
  };
}

export function toServerInput(form: ServerForm): ServerInputDto {
  return {
    name: form.name.trim(),
    host: form.host.trim(),
    accesses: form.accesses.map(toAccessInput),
    ...(form.groupId !== undefined ? { groupId: form.groupId } : {}),
  };
}

/** Kinds that can still be added (one access per protocol). */
export function addableKinds(form: ServerForm): FormAccessKind[] {
  return FORM_ACCESS_KINDS.filter((k) => !form.accesses.some((a) => a.kind === k));
}

/**
 * Where the key a test reports belongs: the SFTP host key, the bastion of a
 * database tunnel or the FTPS certificate.
 */
export function withTrustedKey(a: AccessForm, fingerprint: string): Partial<AccessForm> {
  if (isDatabase(a.kind)) return { tunnel: { ...a.tunnel, hostKey: fingerprint } };
  return { hostKey: fingerprint };
}
