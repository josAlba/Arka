import type { ResourceNodeDto, RunPhase, SchematicDto } from '@/lib/contracts';

/** "MySQL 8.4", "MariaDB 11.4", "SQLite 3.46" or the access name for files. */
export function engineLabel(r: ResourceNodeDto, accessLabel: string): string {
  if (r.kind === 'files') return accessLabel;
  // A SQLite file (ADR-007): the version is the one of the library that copied it.
  if (r.engine === 'sqlite') {
    if (!r.engineVersion) return 'SQLite';
    return /^\d/.test(r.engineVersion) ? `SQLite ${r.engineVersion}` : r.engineVersion;
  }
  if (!r.engineVersion) return accessLabel;
  return /^\d/.test(r.engineVersion) ? `${accessLabel} ${r.engineVersion}` : r.engineVersion;
}

export const PHASE_ORDER: readonly RunPhase[] = ['preparing', 'extracting', 'compressing', 'verifying', 'storing', 'cataloging', 'retention', 'cleanup'];

/** The next scheduled copy that is not already running. */
export function nextRunOf(dto: SchematicDto, now: number): ResourceNodeDto | undefined {
  return dto.resources
    .filter((r) => r.enabled && r.lineState !== 'copying' && r.nextRunAt && Date.parse(r.nextRunAt) > now)
    .sort((a, b) => Date.parse(a.nextRunAt ?? '') - Date.parse(b.nextRunAt ?? ''))[0];
}
