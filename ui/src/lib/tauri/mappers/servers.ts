/**
 * Servers: `ServerSummaryDto`/`ServerDetailDto` → `ServerDto`, accesses
 * (`AccessDetailDto` → `AccessConfigDto`, `AccessInputDto` → `AccessInput`),
 * the diff of an edit (`UpdateServer` + `AddAccess`/`RemoveAccess`) and the
 * result of `TestAccess`.
 */
import type {
  AccessDetailDto,
  AccessInput,
  AccessKindDto,
  AccessTestDto,
  AppearanceDto as BAppearanceDto,
  SshAuthInput,
  SshTunnelInput,
  TunnelDetailDto,
  IpcError,
  LocalFolderInput,
  RegisterServer,
  ServerDetailDto,
  ServerGroupDto as BServerGroupDto,
  ServerSummaryDto,
  SftpJumpDetailDto,
  SftpJumpInput,
  TlsModeInput,
  UpdateServer,
} from '@/bindings';
import type {
  AccessConfigDto,
  AccessInputDto,
  AccessTestResultDto,
  AppearanceDto,
  FtpSecurity,
  LocalFolderDto,
  LoginLender,
  GroupRunResultDto,
  ServerDto,
  ServerGroupDto,
  ServerInputDto,
  SftpJumpConfigDto,
  SftpJumpInputDto,
  TlsMode,
  TunnelConfigDto,
  TunnelInputDto,
} from '@/lib/contracts';
import type { GroupRunDto } from '@/bindings';
import { dropNulls, some } from './common';

// --- Accesses ----------------------------------------------------------------------------

/** `'disabled' | 'preferred' | 'required' | 'verify_identity'` → the 3 modes of the form. */
export function tlsFromBackend(tls: string | null | undefined): TlsMode {
  if (tls === 'disabled' || tls === 'preferred') return tls;
  if (tls === 'required' || tls === 'verify_identity') return 'required';
  return 'preferred';
}

/** `stored` keeps `verify_identity` when the form still says "required". */
export function tlsToBackend(tls: TlsMode, stored?: string | null): TlsModeInput {
  if (tls === 'required' && stored === 'verify_identity') return 'verifyIdentity';
  return tls;
}

/** `'plain' | 'explicit_tls' | 'implicit_tls'` → the form's security. */
export function ftpSecurityFromBackend(raw: string | null | undefined): FtpSecurity {
  if (raw === 'plain') return 'plain';
  if (raw === 'implicit_tls') return 'implicitTls';
  return 'explicitTls';
}

function tunnelFromBackend(t: TunnelDetailDto | null | undefined): TunnelConfigDto | undefined {
  if (!t) return undefined;
  const key = t.authMethod === 'privateKey';
  return {
    via: t.sameServer ? 'server' : 'bastion',
    credentials: t.sftpCredentials ? 'sftp' : 'own',
    host: t.host,
    port: t.port,
    user: t.user,
    auth: key ? 'key' : 'password',
    ...some('privateKeyPath', t.keyPath),
    ...some('hostKey', t.hostKey),
    dbHost: t.dbHost,
  };
}

function tunnelToBackend(t: TunnelInputDto | undefined): SshTunnelInput | null {
  if (!t) return null;
  const where = { sameServer: t.via === 'server', host: t.via === 'bastion' ? (t.host ?? null) : null, dbHost: t.dbHost || null };
  if (t.credentials === 'sftp') return { ...where, useSftpCredentials: true };
  const auth: SshAuthInput =
    t.auth === 'password'
      ? { method: 'password', password: t.password || null }
      : { method: 'privateKey', keyPath: t.privateKeyPath, passphrase: t.passphrase || null };
  return { ...where, useSftpCredentials: false, port: t.port, user: t.user, auth };
}

function jumpFromBackend(j: SftpJumpDetailDto | null | undefined): SftpJumpConfigDto | undefined {
  if (!j) return undefined;
  const key = j.authMethod === 'privateKey';
  return {
    host: j.host,
    port: j.port,
    user: j.user,
    auth: key ? 'key' : 'password',
    ...some('privateKeyPath', j.keyPath),
    ...some('hostKey', j.hostKey),
  };
}

function jumpToBackend(j: SftpJumpInputDto | undefined): SftpJumpInput | undefined {
  if (!j) return undefined;
  const auth: SshAuthInput =
    j.auth === 'password'
      ? { method: 'password', password: j.password || null }
      : { method: 'privateKey', keyPath: j.privateKeyPath ?? '', passphrase: j.passphrase || null };
  return { host: j.host, port: j.port, user: j.user, auth };
}

/** The access whose login another one borrows (SDD §6.2): only SFTP and FTP lend it. */
function lenderFromBackend(k: AccessKindDto | null | undefined): { loginFrom?: LoginLender } {
  return k === 'sftp' || k === 'ftp' ? { loginFrom: k } : {};
}

function lenderToBackend(k: LoginLender | undefined): { loginFrom?: AccessKindDto } {
  return k ? { loginFrom: k } : {};
}

function localFolderFromBackend(f: LocalFolderInput): LocalFolderDto {
  return { path: f.path, ...(f.volume ? { volume: f.volume } : {}) };
}

function localFolderToBackend(f: LocalFolderDto): LocalFolderInput {
  return { path: f.path, volume: f.volume ?? null };
}

/**
 * A stored access as the form sees it. Secrets never travel: the backend does
 * not say whether one is stored, so `hasSecret` is derived from the kind (a
 * database, FTP or SSH password is mandatory; a key passphrase is optional).
 */
export function accessConfigFromBackend(a: AccessDetailDto): AccessConfigDto | null {
  switch (a.kind) {
    case 'local':
      return a.folder ? { kind: 'local', folder: localFolderFromBackend(a.folder) } : { kind: 'local' };
    case 'mysql':
    case 'postgres': {
      const tunnel = tunnelFromBackend(a.tunnel);
      return {
        kind: a.kind,
        port: a.port ?? (a.kind === 'mysql' ? 3306 : 5432),
        user: a.user ?? '',
        tls: tlsFromBackend(a.tls),
        hasSecret: true,
        ...(tunnel ? { tunnel } : {}),
        ...some('certificate', a.hostKey),
        ...lenderFromBackend(a.loginFrom),
      };
    }
    case 'ftp':
      return {
        kind: 'ftp',
        port: a.port ?? 21,
        user: a.user ?? '',
        security: ftpSecurityFromBackend(a.ftpSecurity),
        hasSecret: true,
        ...some('certificate', a.hostKey),
        ...lenderFromBackend(a.loginFrom),
      };
    case 'sftp': {
      const key = a.authMethod === 'privateKey';
      const jump = jumpFromBackend(a.jump);
      return {
        kind: 'sftp',
        port: a.port ?? 22,
        user: a.user ?? '',
        auth: key ? 'key' : 'password',
        ...some('privateKeyPath', a.keyPath),
        hasSecret: !key,
        ...some('hostKey', a.hostKey),
        ...(jump ? { jump } : {}),
      };
    }
    case 'docker': {
      const d = a.docker;
      if (!d) return null;
      const base = { kind: 'docker' as const, via: d.via, socket: d.socket, monitoring: d.monitoring };
      if (d.via !== 'ssh') return { ...base, hasSecret: false };
      const key = a.authMethod === 'privateKey';
      return {
        ...base,
        port: a.port ?? 22,
        user: a.user ?? '',
        auth: key ? 'key' : 'password',
        ...some('privateKeyPath', a.keyPath),
        hasSecret: !key,
        ...some('hostKey', a.hostKey),
      };
    }
    case 'mongo': {
      const tunnel = tunnelFromBackend(a.tunnel);
      return {
        kind: 'mongo',
        port: a.port ?? 27017,
        user: a.user ?? '',
        tls: tlsFromBackend(a.tls),
        hasSecret: true,
        authSource: a.authSource ?? 'admin',
        ...(tunnel ? { tunnel } : {}),
        ...some('certificate', a.hostKey),
        ...lenderFromBackend(a.loginFrom),
      };
    }
    case 'redis':
      return {
        kind: 'redis',
        port: a.port ?? 6379,
        ...some('user', a.user),
        hasSecret: a.hasPassword ?? false,
        copy: a.redisCopy === 'network' ? 'network' : 'ssh',
        ...lenderFromBackend(a.loginFrom),
      };
    default:
      return null;
  }
}

/** An access of the form → `AccessInput`. A missing secret keeps the stored one. */
export function accessInputToBackend(a: AccessInputDto, stored?: AccessDetailDto): AccessInput {
  switch (a.kind) {
    case 'local':
      return a.folder ? { kind: 'local', folder: localFolderToBackend(a.folder) } : { kind: 'local' };
    case 'mysql':
    case 'postgres':
      return {
        kind: a.kind,
        port: a.port,
        user: a.user,
        password: a.password || null,
        tls: tlsToBackend(a.tls, stored?.tls),
        tunnel: tunnelToBackend(a.tunnel),
        ...lenderToBackend(a.loginFrom),
      };
    case 'ftp':
      return { kind: 'ftp', port: a.port, user: a.user, password: a.password || null, security: a.security, ...lenderToBackend(a.loginFrom) };
    case 'sftp': {
      const jump = jumpToBackend(a.jump);
      const withJump = jump ? { jump } : {};
      return a.auth === 'password'
        ? { kind: 'sftp', port: a.port, user: a.user, auth: { method: 'password', password: a.password || null }, ...withJump }
        : {
            kind: 'sftp',
            port: a.port,
            user: a.user,
            auth: { method: 'privateKey', keyPath: a.privateKeyPath, passphrase: a.passphrase || null },
            ...withJump,
          };
    }
    case 'mongo':
      return {
        kind: 'mongo',
        port: a.port,
        user: a.user,
        password: a.password || null,
        tls: tlsToBackend(a.tls, stored?.tls),
        tunnel: tunnelToBackend(a.tunnel),
        authSource: a.authSource?.trim() || null,
        ...lenderToBackend(a.loginFrom),
      };
    case 'redis':
      return {
        kind: 'redis',
        port: a.port,
        user: a.user?.trim() || null,
        // `''` removes the stored password; absent keeps it.
        password: a.password === undefined ? null : a.password,
        copy: a.copy,
        ...lenderToBackend(a.loginFrom),
      };
    case 'docker': {
      const monitoring = a.monitoring ?? null;
      const socket = a.socket ?? null;
      if (a.via !== 'ssh') return { kind: 'docker', monitoring, transport: { via: a.via, socket } };
      return {
        kind: 'docker',
        monitoring,
        transport: {
          via: 'ssh',
          port: a.port,
          user: a.user,
          socket,
          auth:
            a.auth === 'password'
              ? { method: 'password', password: a.password || null }
              : { method: 'privateKey', keyPath: a.privateKeyPath, passphrase: a.passphrase || null },
        },
      };
    }
  }
}

/** The fingerprint an access already trusts (SFTP, the tunnel of a database, FTPS). */
export function storedFingerprint(a: AccessDetailDto | undefined): string | undefined {
  if (!a) return undefined;
  // A database: its tunnel's host key or, reached directly, its TLS certificate.
  if ((a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && a.tunnel) return a.tunnel.hostKey ?? undefined;
  return a.hostKey ?? undefined;
}

// --- Servers -----------------------------------------------------------------------------

/** `GetServer` → `ServerDto` (the cards, the editor and the delete dialog). */
export function serverFromBackend(d: ServerDetailDto): ServerDto {
  return serverFromSummary(d.summary, d.accesses, d.plans.map((p) => p.id));
}

/**
 * A `ListServers` row → `ServerDto`: its `accessDetails` and the ids of its tasks (from
 * `ListPlans`) spare one `GetServer` per server.
 */
export function serverFromSummary(s: ServerSummaryDto, accesses: readonly AccessDetailDto[], planIds: readonly string[]): ServerDto {
  return {
    id: s.id,
    name: s.name,
    host: s.host,
    health: s.health,
    ...some('latencyMs', s.latencyMs),
    ...some('offlineSince', s.offlineSince),
    accesses: [...s.accesses],
    ...some('groupId', s.groupId),
    identity: dropNulls(s.identity),
    accessConfigs: accesses.map(accessConfigFromBackend).filter((c): c is AccessConfigDto => c !== null),
    planIds: [...planIds],
  };
}

// --- Server groups -----------------------------------------------------------------------

export function serverGroupFromBackend(g: BServerGroupDto): ServerGroupDto {
  return dropNulls(g);
}

// --- Appearance (SDD §6.10.1) ------------------------------------------------------------

/** `AppearanceDto` of the UI (absent = inherit) → the command input (`null` = inherit). */
export function appearanceToBackend(a: AppearanceDto): BAppearanceDto {
  return { color: a.color ?? null, icon: a.icon ?? null };
}

/** Bytes of an upload → base64 (what `uploadImage` takes). */
export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

export function groupRunFromBackend(r: GroupRunDto): GroupRunResultDto {
  return { queued: r.queued.length, alreadyRunning: r.alreadyRunning, offline: r.offline };
}

export function registerServerToBackend(input: ServerInputDto): RegisterServer {
  return {
    name: input.name.trim(),
    host: input.host.trim(),
    tags: [],
    accesses: input.accesses.map((a) => accessInputToBackend(a)),
    groupId: input.groupId ?? null,
  };
}

/** What saving an edited server takes, in this order: add, update, remove. */
export interface ServerEdit {
  add: AccessInput[];
  update: UpdateServer;
  remove: AccessKindDto[];
  /** `undefined`: the group did not change; otherwise `MoveServerToGroup` (`null` = none). */
  moveTo?: string | null;
}

/**
 * `UpdateServer` changes name, host and the accesses the server already has;
 * new kinds go through `AddAccess` and missing ones through `RemoveAccess`
 * (added first, so a server never runs out of accesses). Tags are kept.
 */
export function serverEditToBackend(current: ServerDetailDto, input: ServerInputDto): ServerEdit {
  const stored = new Map(current.accesses.map((a) => [a.kind, a]));
  const wanted = new Set<AccessKindDto>(input.accesses.map((a) => a.kind));
  // Docker with the SFTP credentials needs the SFTP access, and an access that borrows the
  // login of SFTP or FTP needs it (SDD §6.2): added after them, removed before them.
  const dockerLast = (a: { kind: string }) => (a.kind === 'docker' ? 1 : 0);
  const borrowerLast = (a: AccessInputDto) => ('loginFrom' in a && a.loginFrom ? 2 : 0) + dockerLast(a);
  const lenderLast = (k: string) => (k === 'sftp' ? 2 : k === 'ftp' ? 1 : 0) - dockerLast({ kind: k });
  return {
    add: input.accesses
      .filter((a) => !stored.has(a.kind))
      .sort((a, b) => borrowerLast(a) - borrowerLast(b))
      .map((a) => accessInputToBackend(a)),
    update: {
      serverId: current.summary.id,
      name: input.name.trim(),
      host: input.host.trim(),
      tags: [...current.summary.tags],
      accesses: input.accesses.filter((a) => stored.has(a.kind)).map((a) => accessInputToBackend(a, stored.get(a.kind))),
    },
    // Only kinds the form shows can be removed.
    remove: current.accesses
      .filter((a) => accessConfigFromBackend(a) !== null)
      .map((a) => a.kind)
      .filter((k) => !wanted.has(k))
      .sort((a, b) => lenderLast(a) - lenderLast(b)),
    ...(input.groupId !== undefined && (input.groupId ?? null) !== (current.summary.groupId ?? null) ? { moveTo: input.groupId } : {}),
  };
}

// --- TestAccess --------------------------------------------------------------------------

/**
 * `SHA256:…` → its hash name; the algorithm of the key itself is not reported. `tunnel`: the
 * database access goes through an SSH tunnel (its key is the bastion's; without one, the key
 * of a database is its TLS certificate).
 */
export function accessTestFromBackend(t: AccessTestDto, storedHostKey?: string | null, tunnel = false): AccessTestResultDto {
  const hostKey = t.hostKey ?? null;
  const database = t.kind === 'mysql' || t.kind === 'postgres' || t.kind === 'mongo';
  const subject = t.jump ? 'bastion' : t.kind === 'ftp' ? 'certificate' : database ? (tunnel ? 'tunnel' : 'certificate') : t.kind === 'sftp' || t.kind === 'docker' ? 'ssh' : 'tunnel';
  return {
    ok: true,
    authenticated: t.authenticated,
    // Stopped before logging in: there is no latency of a login to show.
    ...(t.authenticated ? { latencyMs: t.latencyMs } : {}),
    ...some('serverVersion', t.serverVersion),
    ...(hostKey
      ? {
          hostKey: {
            subject,
            fingerprint: hostKey,
            trusted: t.hostKeyTrusted,
            changed: !t.hostKeyTrusted && subject !== 'bastion' && !!storedHostKey && storedHostKey !== hostKey,
          },
        }
      : {}),
  };
}

type TestErrorCode = NonNullable<AccessTestResultDto['error']>['code'];

/** Connector codes (`ConnectorErrorKind`) → the hints of the test panel. */
const CONNECTOR: Record<string, TestErrorCode> = {
  Timeout: 'timeout',
  Network: 'refused',
  AuthFailed: 'auth',
  PermissionDenied: 'auth',
  Tls: 'tls',
};

/**
 * A failed `TestAccess` (`code: 'connector'`, details `connector error <Kind>: <message>`)
 * → a failed result for the panel.
 */
export function accessTestFailure(error: IpcError): AccessTestResultDto {
  const m = /^connector error (\w+): ([\s\S]*)$/.exec(error.details);
  const kind = m?.[1] ?? '';
  const message = (m?.[2] ?? error.details).trim();
  let code: TestErrorCode = CONNECTOR[kind] ?? 'unknown';
  if (kind === 'Network' && /resolve|lookup|dns|not known|no such host/i.test(message)) code = 'dns';
  if (kind === 'Network' && /timed? ?out/i.test(message)) code = 'timeout';
  return { ok: false, error: { code, message } };
}
