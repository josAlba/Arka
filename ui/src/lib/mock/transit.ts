/** The transit lock of an access (mirrors `Access::transit` of the domain, SDD §14.3). */
import type { AccessConfigDto, TransitDto } from '@/lib/contracts';

export function transitOf(a: AccessConfigDto | undefined): TransitDto | undefined {
  if (!a || a.kind === 'local') return undefined;
  if (a.kind === 'docker') return a.via === 'local' ? undefined : { encrypted: true, channel: 'ssh' };
  if (a.kind === 'sftp') return { encrypted: true, channel: 'ssh' };
  if (a.kind === 'ftp') return a.security === 'plain' ? { encrypted: false, channel: 'plainFtp' } : { encrypted: true, channel: 'ftps' };
  // Redis: through SSH, or the RDB in clear over the network (RF-57).
  if (a.kind === 'redis') return a.copy === 'ssh' ? { encrypted: true, channel: 'ssh' } : { encrypted: false, channel: 'plainDatabase' };
  if (a.tunnel) return { encrypted: true, channel: 'sshTunnel' };
  if (a.tls === 'disabled') return { encrypted: false, channel: 'plainDatabase' };
  return { encrypted: true, channel: a.tls === 'required' ? 'tls' : 'tlsIfOffered' };
}
