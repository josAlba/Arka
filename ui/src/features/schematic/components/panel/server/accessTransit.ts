/**
 * How each access of a server travels (SDD §14.3 "Seguridad a la vista"), for the access
 * list of the server panel. The same rules as `Access::transit` in the domain. Pure.
 */
import type { AccessConfigDto, AccessKind, TransitDto } from '@/lib/contracts';

/** `undefined`: the access is this same computer (nothing travels). */
export function accessTransit(config: AccessConfigDto): TransitDto | undefined {
  switch (config.kind) {
    case 'sftp':
      return { encrypted: true, channel: 'ssh' };
    case 'ftp':
      return config.security === 'plain' ? { encrypted: false, channel: 'plainFtp' } : { encrypted: true, channel: 'ftps' };
    case 'mysql':
    case 'postgres':
      if (config.tunnel) return { encrypted: true, channel: 'sshTunnel' };
      if (config.tls === 'disabled') return { encrypted: false, channel: 'plainDatabase' };
      if (config.tls === 'preferred') return { encrypted: true, channel: 'tlsIfOffered' };
      return { encrypted: true, channel: 'tls' };
    case 'docker':
      return config.via === 'local' ? undefined : { encrypted: true, channel: 'ssh' };
    case 'local':
      return undefined;
  }
}

/** Order of the access list: files first (what the explorer uses), then databases, Docker. */
const ORDER: Record<AccessKind, number> = { sftp: 0, ftp: 1, local: 2, mysql: 3, postgres: 4, docker: 5, mongo: 6, redis: 7 };

export function sortAccesses<T extends { kind: AccessKind }>(items: readonly T[]): T[] {
  return [...items].sort((a, b) => ORDER[a.kind] - ORDER[b.kind]);
}

/** "deploy@:22", "backup@:3306"… (the folder of the local access, if it has one). */
export function accessEndpoint(config: AccessConfigDto): string | undefined {
  switch (config.kind) {
    case 'local':
      return config.folder?.path;
    case 'docker':
      return config.via === 'local' ? config.socket : config.user ? `${config.user} · :${config.port ?? 22}` : config.socket;
    default:
      return `${config.user} · :${config.port}`;
  }
}
