/** Validation of the server form (mirrors the `Server` invariants of SDD §6.2). */
import { hostIsOptional, isDatabase, lenderOf, tunnelOn, usesSftpLogin, type AccessForm, type FormAccessKind, type ServerForm } from './form';

export type NameIssue = 'required' | 'taken';
export type HostIssue = 'required' | 'invalid';
export interface AccessIssues {
  port?: 'range';
  user?: 'required';
  keyPath?: 'required';
  password?: 'required';
  tunnelHost?: 'required' | 'invalid';
  tunnelPort?: 'range';
  tunnelUser?: 'required';
  tunnelKeyPath?: 'required';
  tunnelPassword?: 'required';
  /** The database host as seen from the SSH host. */
  tunnelDbHost?: 'invalid';
  /** The tunnel borrows the SFTP login, but the server has no SFTP access. */
  tunnelSftp?: 'missing';
  /** Docker with the SFTP credentials, but the server has no SFTP access. */
  dockerSftp?: 'missing';
  /** Docker socket: an absolute path. */
  dockerSocket?: 'invalid';
  /** The SFTP bastion (`ProxyJump`). */
  jumpHost?: 'required' | 'invalid';
  jumpPort?: 'range';
  jumpUser?: 'required';
  jumpKeyPath?: 'required';
  jumpPassword?: 'required';
  /** Local folder: an absolute path. */
  folder?: 'invalid';
  /** It borrows the login of an access the server no longer has (or that has no password). */
  loginFrom?: 'missing';
}

export interface ServerFormErrors {
  name?: NameIssue;
  host?: HostIssue;
  accesses?: 'required';
  access: Partial<Record<FormAccessKind, AccessIssues>>;
}

const HOST_RE = /^(?:\[[0-9a-fA-F:]+\]|[a-zA-Z0-9](?:[a-zA-Z0-9._-]*[a-zA-Z0-9])?)$/;

export function validateHost(host: string): HostIssue | null {
  const h = host.trim();
  if (!h) return 'required';
  return HOST_RE.test(h) ? null : 'invalid';
}

export function validateAccess(a: AccessForm, mode: 'create' | 'edit'): AccessIssues {
  const issues: AccessIssues = {};
  if (a.kind === 'local') {
    const folder = a.folder.trim();
    // `/Users/ana` or a Windows drive path (`C:\Users\ana`).
    if (folder && !folder.startsWith('/') && !/^[a-zA-Z]:[\\/]/.test(folder)) issues.folder = 'invalid';
    return issues;
  }
  if (a.kind === 'docker') {
    const socket = a.docker.socket.trim();
    if (socket && (!socket.startsWith('/') || socket.split('/').includes('..'))) issues.dockerSocket = 'invalid';
    // Only its own SSH login has fields of its own (the SFTP credentials are the SFTP access's).
    if (a.docker.via !== 'ssh') return issues;
  }
  if (!Number.isInteger(a.port) || a.port < 1 || a.port > 65_535) issues.port = 'range';
  // Redis: the ACL user and the password are optional (`requirepass` or none).
  if (a.kind === 'redis') return issues;
  if (a.loginFrom) {
    // The user and the password are the lender's (`validateServerForm` checks it is there).
    if (isDatabase(a.kind)) return { ...issues, ...validateTunnel(a, mode) };
    return issues;
  }
  if (!a.user.trim()) issues.user = 'required';
  const ssh = a.kind === 'sftp' || a.kind === 'docker';
  if (ssh && a.auth === 'key' && !a.privateKeyPath.trim()) issues.keyPath = 'required';
  const needsPassword =
    a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo' || a.kind === 'ftp' || (ssh && a.auth === 'password');
  // A new access needs its secret; an existing one keeps the keychain entry.
  if (needsPassword && !a.password && !(mode === 'edit' && a.hasSecret)) issues.password = 'required';
  if (a.kind === 'sftp') Object.assign(issues, validateJump(a, mode));
  return { ...issues, ...validateTunnel(a, mode) };
}

/** The bastion of an SFTP access (`ProxyJump`). */
function validateJump(a: AccessForm, mode: 'create' | 'edit'): AccessIssues {
  const issues: AccessIssues = {};
  const j = a.jump;
  if (!j.enabled) return issues;
  const host = validateHost(j.host);
  if (host) issues.jumpHost = host;
  if (!Number.isInteger(j.port) || j.port < 1 || j.port > 65_535) issues.jumpPort = 'range';
  if (!j.user.trim()) issues.jumpUser = 'required';
  // The bastion never borrows the SFTP login: it always has its own credentials.
  if (j.auth === 'key' && !j.privateKeyPath.trim()) issues.jumpKeyPath = 'required';
  if (j.auth === 'password' && !j.password && !(mode === 'edit' && j.hasSecret)) issues.jumpPassword = 'required';
  return issues;
}

/** The SSH tunnel of a database access. */
function validateTunnel(a: AccessForm, mode: 'create' | 'edit'): AccessIssues {
  const issues: AccessIssues = {};
  const t = a.tunnel;
  if ((a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && tunnelOn(t)) {
    if (t.mode === 'bastion') {
      const host = validateHost(t.host);
      if (host) issues.tunnelHost = host;
    }
    if (t.dbHost.trim() && validateHost(t.dbHost)) issues.tunnelDbHost = 'invalid';
    // With the SFTP login, the SSH fields are the SFTP access's.
    if (usesSftpLogin(t)) return issues;
    if (!Number.isInteger(t.port) || t.port < 1 || t.port > 65_535) issues.tunnelPort = 'range';
    if (!t.user.trim()) issues.tunnelUser = 'required';
    if (t.auth === 'key' && !t.privateKeyPath.trim()) issues.tunnelKeyPath = 'required';
    if (t.auth === 'password' && !t.password && !(mode === 'edit' && t.hasSecret)) issues.tunnelPassword = 'required';
  }
  return issues;
}

export function validateServerForm(
  form: ServerForm,
  existing: readonly { id: string; name: string }[],
  mode: 'create' | 'edit',
  selfId?: string,
): ServerFormErrors {
  const errors: ServerFormErrors = { access: {} };
  const name = form.name.trim();
  if (!name) errors.name = 'required';
  else if (existing.some((s) => s.id !== selfId && s.name.trim().toLowerCase() === name.toLowerCase())) errors.name = 'taken';
  // With only accesses of this computer an empty host is `localhost`.
  const host = !form.host.trim() && hostIsOptional(form) ? null : validateHost(form.host);
  if (host) errors.host = host;
  if (form.accesses.length === 0) errors.accesses = 'required';
  for (const a of form.accesses) {
    const issues = validateAccess(a, mode);
    const hasSftp = form.accesses.some((x) => x.kind === 'sftp');
    if (a.kind === 'docker' && a.docker.via === 'sftp' && !hasSftp) issues.dockerSftp = 'missing';
    if ((a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && usesSftpLogin(a.tunnel) && !hasSftp) issues.tunnelSftp = 'missing';
    // Redis through SSH borrows the login of the SFTP access.
    if (a.kind === 'redis' && a.redisCopy === 'ssh' && !hasSftp) issues.dockerSftp = 'missing';
    // A borrowed login needs its lender, with a password (SDD §6.2).
    if (a.loginFrom) {
      const lender = lenderOf(form, a);
      if (!lender || (lender.kind === 'sftp' && lender.auth !== 'password') || lender.loginFrom) issues.loginFrom = 'missing';
    }
    if (Object.keys(issues).length > 0) errors.access[a.kind] = issues;
  }
  return errors;
}

export function hasErrors(e: ServerFormErrors): boolean {
  return Boolean(e.name || e.host || e.accesses || Object.keys(e.access).length > 0);
}
