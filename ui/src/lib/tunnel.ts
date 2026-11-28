/**
 * Where an SSH tunnel of a database connects (SDD §6.2), resolved like the domain does
 * (`SshTunnel::resolve`): the server itself or the bastion, and its own login or the SFTP one.
 * Pure: the editor (whose key a test reports) and the mock backend use it.
 */
import type { TunnelInputDto } from './contracts';

export const LOOPBACK = '127.0.0.1';

/** The SFTP login a tunnel can borrow (an SFTP access input or its stored config). */
export interface SftpLogin {
  port: number;
  user: string;
  auth: 'password' | 'key';
  password?: string;
  privateKeyPath?: string;
}

export interface ResolvedTunnel {
  /** The SSH host and port it connects to. */
  host: string;
  port: number;
  user: string;
  auth: 'password' | 'key';
  password?: string;
  privateKeyPath?: string;
  /** The database host as seen from the SSH host. */
  dbHost: string;
}

/** The database host a tunnel reaches by default. */
export function defaultDbHost(via: TunnelInputDto['via'], serverHost: string): string {
  return via === 'server' ? LOOPBACK : serverHost;
}

/** `null` when it borrows the SFTP login and the server has no SFTP access. */
export function resolveTunnel(t: TunnelInputDto, serverHost: string, sftp: SftpLogin | undefined): ResolvedTunnel | null {
  const host = t.via === 'server' ? serverHost.trim() : (t.host ?? '').trim();
  const dbHost = t.dbHost?.trim() || defaultDbHost(t.via, serverHost.trim());
  if (t.credentials === 'sftp') {
    if (!sftp) return null;
    return {
      host,
      port: sftp.port,
      user: sftp.user,
      auth: sftp.auth,
      ...(sftp.password ? { password: sftp.password } : {}),
      ...(sftp.privateKeyPath ? { privateKeyPath: sftp.privateKeyPath } : {}),
      dbHost,
    };
  }
  return {
    host,
    port: t.port,
    user: t.user,
    auth: t.auth,
    ...(t.auth === 'password' ? (t.password ? { password: t.password } : {}) : { privateKeyPath: t.privateKeyPath }),
    dbHost,
  };
}
