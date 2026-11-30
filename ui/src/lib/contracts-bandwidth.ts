/**
 * Bandwidth limits (SDD §10.17, §15): the general limit, the one of each network destination
 * and of each server. Types generated in `bindings.ts`; hooks in `ipc-bandwidth.ts`.
 */
import type { BandwidthDto, BandwidthPolicyDto } from '@/bindings';

export type { BandwidthDto, BandwidthNowDto, BandwidthPolicyDto, BandwidthWindowDto, DestinationBandwidthDto, ServerBandwidthDto } from '@/bindings';

export interface BandwidthBackend {
  /** `GetBandwidth` — every limit, and the ones in force now. */
  getBandwidth(): Promise<BandwidthDto>;
  /** `SetGlobalBandwidth` — the general limit (`null`: none). */
  setGlobalBandwidth(policy: BandwidthPolicyDto | null): Promise<void>;
  /** `SetDestinationBandwidth` — the limit of a network destination (`null`: none). */
  setDestinationBandwidth(destinationId: string, policy: BandwidthPolicyDto | null): Promise<void>;
  /** `SetServerBandwidth` — the limit of a server and whether it applies to its databases. */
  setServerBandwidth(serverId: string, policy: BandwidthPolicyDto | null, applyToDatabases: boolean): Promise<void>;
}
