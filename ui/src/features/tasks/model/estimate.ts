/**
 * Rough estimates shown while configuring a task (not domain state): how much
 * a version takes and how long a copy lasts for a compression setting. They
 * only drive previews; the real figures come from the runs.
 */
import type { BackupOptionsDto, ResourceKind } from '@/lib/contracts';

/** stored / original for a kind of data and a compression setting. */
export function compressionRatio(kind: ResourceKind, options: Pick<BackupOptionsDto, 'compressionLevel' | 'method'>): number {
  const level = Math.min(9, Math.max(0, options.compressionLevel));
  const zstd = options.method === 'zstd' ? 0.9 : 1;
  return kind === 'database' ? (0.11 + (9 - level) * 0.014) * zstd : Math.min(0.98, (0.55 + (9 - level) * 0.03) * zstd);
}

/** Seconds a copy of `bytes` takes: higher levels compress slower (Zstd is faster per level). */
export function estimateDurationS(bytes: number, options: Pick<BackupOptionsDto, 'compressionLevel' | 'method'>): number {
  const level = Math.min(9, Math.max(0, options.compressionLevel));
  const base = 48e6; // bytes/s at level 0 (network-bound)
  const cost = 1 + level * (options.method === 'zstd' ? 0.07 : 0.13);
  return bytes / (base / cost);
}

/** The maximum time proposed for a copy: three times its estimate, never below an hour. */
export function suggestedTimeoutMinutes(estimatedSeconds: number | undefined): number {
  if (estimatedSeconds === undefined || !Number.isFinite(estimatedSeconds) || estimatedSeconds <= 0) return 60;
  return Math.min(1440, Math.max(60, Math.ceil((estimatedSeconds * 3) / 60)));
}

/**
 * The maximum time worth proposing to the user ("Usar N min"): only with a real estimate and
 * only when it raises the current limit (lowering it could cut copies that fit today).
 */
export function timeoutSuggestion(estimatedSeconds: number | undefined, currentMinutes: number): number | null {
  if (estimatedSeconds === undefined || !Number.isFinite(estimatedSeconds) || estimatedSeconds <= 0) return null;
  const suggested = suggestedTimeoutMinutes(estimatedSeconds);
  return suggested > currentMinutes ? suggested : null;
}

export function estimateStoredBytes(kind: ResourceKind, sourceBytes: number, options: Pick<BackupOptionsDto, 'compressionLevel' | 'method'>): number {
  return Math.round(sourceBytes * compressionRatio(kind, options));
}
