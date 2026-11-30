/** The transit lock of an access (mirrors `Access::transit_security` of the domain, SDD §14.3). */
import type { AccessConfigDto, TransitChannel, TransitDto, TransitSecurity } from '@/lib/contracts';

const lock = (channel: TransitChannel, security: TransitSecurity): TransitDto => ({ encrypted: security !== 'open', security, channel });

export function transitOf(a: AccessConfigDto | undefined): TransitDto | undefined {
  if (!a || a.kind === 'local') return undefined;
  if (a.kind === 'docker') return a.via === 'local' ? undefined : lock('ssh', 'verified');
  if (a.kind === 'sftp') return lock('ssh', 'verified');
  if (a.kind === 'ftp') return a.security === 'plain' ? lock('plainFtp', 'open') : lock('ftps', 'verified');
  // Redis: through SSH, or the RDB in clear over the network (RF-57).
  if (a.kind === 'redis') return a.copy === 'ssh' ? lock('ssh', 'verified') : lock('plainDatabase', 'open');
  if (a.tunnel) return lock('sshTunnel', 'verified');
  if (a.tls === 'disabled') return lock('plainDatabase', 'open');
  // A pinned certificate is verified (and `preferred` never falls back to clear text).
  const pinned = a.certificate !== undefined;
  if (a.tls === 'preferred') return lock('tlsIfOffered', pinned ? 'verified' : 'open');
  if (a.tls === 'required') return lock('tls', pinned ? 'verified' : 'unverified');
  return lock('tls', 'verified');
}
