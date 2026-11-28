/**
 * Readable retention (SDD §7.3): the presets of the wizard and a one-line
 * summary of any policy. Presentation only — evaluation lives in the backend.
 */
import type { TFunction } from 'i18next';
import type { RetentionPolicyDto } from './contracts';
import { formatBytes } from './format';

const GB = 1e9;

export type RetentionPresetId = 'basic' | 'recommended' | 'limited' | 'all' | 'custom';

export const RETENTION_PRESETS: Record<Exclude<RetentionPresetId, 'custom'>, RetentionPolicyDto> = {
  basic: { keepLast: 7, minKeep: 1 },
  recommended: { gfs: { daily: 7, weekly: 4, monthly: 6, yearly: 1 }, minKeep: 1 },
  limited: { keepLast: 5, maxTotalBytes: 20 * GB, minKeep: 1 },
  all: { minKeep: 1 },
};

export const PRESET_ORDER: readonly RetentionPresetId[] = ['basic', 'recommended', 'limited', 'all', 'custom'];

function samePolicy(a: RetentionPolicyDto, b: RetentionPolicyDto): boolean {
  return (
    a.keepLast === b.keepLast &&
    a.keepWithinDays === b.keepWithinDays &&
    a.maxTotalBytes === b.maxTotalBytes &&
    a.minKeep === b.minKeep &&
    JSON.stringify(a.gfs ?? null) === JSON.stringify(b.gfs ?? null)
  );
}

/** Which preset a policy is (or `custom`). */
export function presetOf(policy: RetentionPolicyDto): RetentionPresetId {
  for (const [id, preset] of Object.entries(RETENTION_PRESETS)) {
    if (samePolicy(policy, preset)) return id as RetentionPresetId; // keys of RETENTION_PRESETS
  }
  return 'custom';
}

/** "Últimas 7 copias", "GFS 7 · 4 · 6 · 1", "Últimas 5 + máximo 20 GB", "Conservar todo". */
export function describeRetention(policy: RetentionPolicyDto, t: TFunction, locale: string): string {
  const parts: string[] = [];
  if (policy.keepLast !== undefined) parts.push(t('retention.summary.keepLast', { count: policy.keepLast }));
  if (policy.keepWithinDays !== undefined) parts.push(t('retention.summary.keepWithin', { count: policy.keepWithinDays }));
  if (policy.gfs) {
    const g = policy.gfs;
    parts.push(t('retention.summary.gfs', { daily: g.daily, weekly: g.weekly, monthly: g.monthly, yearly: g.yearly }));
  }
  if (parts.length === 0) parts.push(t('retention.summary.all'));
  if (policy.maxTotalBytes !== undefined) parts.push(t('retention.summary.max', { size: formatBytes(policy.maxTotalBytes, locale) }));
  const text = parts.join(' + ');
  return text.charAt(0).toLocaleUpperCase() + text.slice(1);
}

export type RetentionIssue = 'keepLast' | 'keepWithin' | 'gfs' | 'maxTotal' | 'minKeep';

/** Form validation of the custom editor (mirrors the domain VOs). */
export function validateRetention(policy: RetentionPolicyDto): RetentionIssue[] {
  const issues: RetentionIssue[] = [];
  const int = (n: number) => Number.isInteger(n);
  if (policy.keepLast !== undefined && (!int(policy.keepLast) || policy.keepLast < 1 || policy.keepLast > 10_000)) issues.push('keepLast');
  if (policy.keepWithinDays !== undefined && (!int(policy.keepWithinDays) || policy.keepWithinDays < 1 || policy.keepWithinDays > 3650))
    issues.push('keepWithin');
  if (policy.gfs) {
    const v = Object.values(policy.gfs);
    if (v.some((x) => !int(x) || x < 0 || x > 1000) || v.every((x) => x === 0)) issues.push('gfs');
  }
  if (policy.maxTotalBytes !== undefined && !(policy.maxTotalBytes > 0)) issues.push('maxTotal');
  if (!int(policy.minKeep) || policy.minKeep < 1 || policy.minKeep > 1000) issues.push('minKeep');
  return issues;
}
