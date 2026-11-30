/**
 * How an access of the form travels (SDD §14.3 "Seguridad a la vista"): the three-state lock
 * of the server wizard, with the same rules as `Access::transit_security` in the domain (and
 * `accessTransit` of the server panel). Pure.
 */
import type { TransitChannel, TransitDto, TransitSecurity } from '@/lib/contracts';
import { isDatabase, tunnelOn, type AccessForm } from './form';

const lock = (channel: TransitChannel, security: TransitSecurity): TransitDto => ({ encrypted: security !== 'open', security, channel });

/** `undefined`: the access is this same computer (nothing travels). */
export function formTransit(a: AccessForm): TransitDto | undefined {
  if (isDatabase(a.kind)) {
    if (tunnelOn(a.tunnel)) return lock('sshTunnel', 'verified');
    if (a.tls === 'disabled') return lock('plainDatabase', 'open');
    // A confirmed certificate is verified, and `preferred` then never falls back to clear text.
    const pinned = a.certificate !== undefined;
    if (a.tls === 'preferred') return lock('tlsIfOffered', pinned ? 'verified' : 'open');
    return lock('tls', pinned ? 'verified' : 'unverified');
  }
  switch (a.kind) {
    case 'sftp':
      return lock('ssh', 'verified');
    case 'ftp':
      return a.ftpSecurity === 'plain' ? lock('plainFtp', 'open') : lock('ftps', 'verified');
    case 'redis':
      return a.redisCopy === 'ssh' ? lock('ssh', 'verified') : lock('plainDatabase', 'open');
    case 'docker':
      return a.docker.via === 'local' ? undefined : lock('ssh', 'verified');
    default:
      return undefined;
  }
}
