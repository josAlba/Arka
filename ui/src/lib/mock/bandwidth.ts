/**
 * Bandwidth limits in the browser (SDD §10.17): kept in memory, with the destinations and
 * servers of the mock world. Network destinations (SFTP, FTP, S3, WebDAV) and servers other
 * than this computer can be limited.
 */
import type { BandwidthPolicyDto } from '@/bindings';
import type { BandwidthBackend } from '../contracts-bandwidth';
import { isUnlimited, limitsAt, validatePolicy } from '@/features/settings/model/bandwidth';

export interface BandwidthWorld {
  destinations: () => Promise<{ id: string; name: string; network: boolean }[]>;
  servers: () => Promise<{ id: string; name: string; local: boolean }[]>;
}

function check(policy: BandwidthPolicyDto | null): BandwidthPolicyDto | null {
  if (policy && validatePolicy(policy).length > 0) throw new Error('invalid bandwidth policy');
  return isUnlimited(policy) ? null : policy;
}

export function createMockBandwidth(delay: <T>(value: () => T) => Promise<T>, world: BandwidthWorld): BandwidthBackend {
  let general: BandwidthPolicyDto | null = null;
  const destinations = new Map<string, BandwidthPolicyDto>();
  const servers = new Map<string, { policy: BandwidthPolicyDto; applyToDatabases: boolean }>();
  const now = (p: BandwidthPolicyDto | null | undefined) => limitsAt(p, new Date());
  return {
    getBandwidth: async () => {
      const [ds, ss] = await Promise.all([world.destinations(), world.servers()]);
      return delay(() => ({
        general,
        generalNow: now(general),
        destinations: ds.map((d) => ({
          destinationId: d.id,
          name: d.name,
          limitable: d.network,
          policy: destinations.get(d.id) ?? null,
          now: now(destinations.get(d.id)),
        })),
        servers: ss.map((s) => ({
          serverId: s.id,
          name: s.name,
          limitable: !s.local,
          policy: servers.get(s.id)?.policy ?? null,
          applyToDatabases: servers.get(s.id)?.applyToDatabases ?? false,
          now: now(servers.get(s.id)?.policy),
        })),
      }));
    },
    setGlobalBandwidth: (policy) =>
      delay(() => {
        general = check(policy);
      }),
    setDestinationBandwidth: (destinationId, policy) =>
      delay(() => {
        const p = check(policy);
        if (p) destinations.set(destinationId, p);
        else destinations.delete(destinationId);
      }),
    setServerBandwidth: (serverId, policy, applyToDatabases) =>
      delay(() => {
        const p = check(policy);
        if (p) servers.set(serverId, { policy: p, applyToDatabases });
        else servers.delete(serverId);
      }),
  };
}
