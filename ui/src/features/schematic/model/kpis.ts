import type { SchematicDto } from '@/lib/contracts';

export interface Kpis {
  enabled: number;
  upToDate: number;
  copying: number;
  errors: number;
  warnings: number;
  freeBytes: number;
}

/** KPI strip (SDD §14.2): counts of the read model's line states. */
export function computeKpis(dto: SchematicDto): Kpis {
  const enabled = dto.resources.filter((r) => r.enabled);
  return {
    enabled: enabled.length,
    upToDate: enabled.filter((r) => r.lineState === 'healthy' || r.lineState === 'copying' || r.lineState === 'pending').length,
    copying: dto.resources.filter((r) => r.lineState === 'copying').length,
    errors: dto.resources.filter((r) => r.lineState === 'error' || r.lineState === 'offline').length,
    warnings: dto.resources.filter((r) => r.lineState === 'warning').length,
    freeBytes: dto.localNode.freeBytes,
  };
}
