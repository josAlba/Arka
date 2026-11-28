import type { Tone } from '@/design-system/tone';
import type { Health } from '@/lib/contracts';

/** Tone of a server's health (border, badge, heartbeat). */
export const HEALTH_TONE: Record<Health, Tone> = {
  online: 'ok',
  degraded: 'warn',
  offline: 'err',
  unknown: 'off',
};

export interface HealthCounts {
  online: number;
  degraded: number;
  offline: number;
  unknown: number;
}

export function countHealth(servers: readonly { health: Health }[]): HealthCounts {
  const out: HealthCounts = { online: 0, degraded: 0, offline: 0, unknown: 0 };
  for (const s of servers) out[s.health]++;
  return out;
}
