/**
 * Client-side `RetentionEvaluator` — SDD §7.2, step by step:
 *  1. no keep_* rule and no GFS → keep everything;
 *  2. keep if pinned, the newest one, among the `keepLast` newest, younger than
 *     `keepWithinDays`, or the newest of its day / ISO week / month / year inside
 *     the GFS quotas (periods in local time, as the backend);
 *  3. the rest is deleted;
 *  4. `maxTotalBytes`: delete the oldest unprotected survivors until it fits,
 *     never below `minKeep`; if it still does not fit → `quotaExceeded`.
 *  `minKeep` is also a floor for step 3 (the newest deleted ones come back).
 * Pure: the real one lives in `crates/domain`; this mirrors it for the client-side
 * 90-day preview of the wizard (both backends) and for the mock.
 */
import type { DeletionCause, RetentionPolicyDto, RetentionReason } from '../contracts';

const DAY_MS = 86_400_000;

export interface RetentionItem {
  id: string;
  at: number;
  bytes: number;
  pinned: boolean;
}

export interface RetentionOutcome {
  /** Survivors with every rule that keeps them. */
  kept: Map<string, RetentionReason[]>;
  /** Deleted ids with the step that deleted them. */
  deleted: Map<string, DeletionCause>;
  keptBytes: number;
  quotaExceeded: boolean;
}

export function hasRules(policy: RetentionPolicyDto): boolean {
  return policy.keepLast !== undefined || policy.keepWithinDays !== undefined || policy.gfs !== undefined;
}

// GFS periods use the LOCAL time zone, like `crates/domain` (`RetentionEvaluator` is
// called with the system time zone, the same zone the scheduler fires in): a 00:30 copy
// belongs to the day it was taken on the user's clock.
const dayKey = (d: Date) => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;
const monthKey = (d: Date) => `${d.getFullYear()}-${d.getMonth()}`;
const yearKey = (d: Date) => String(d.getFullYear());

/** ISO-8601 week ("2026-W48") of the local calendar date (as the backend). */
export function isoWeekKey(d: Date): string {
  const t = new Date(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()));
  const dayNum = t.getUTCDay() || 7;
  t.setUTCDate(t.getUTCDate() + 4 - dayNum); // Thursday of this week decides the year
  const yearStart = Date.UTC(t.getUTCFullYear(), 0, 1);
  const week = Math.ceil(((t.getTime() - yearStart) / DAY_MS + 1) / 7);
  return `${t.getUTCFullYear()}-W${week}`;
}

/** Newest item of each of the newest `quota` periods (items sorted newest first). */
function newestPerPeriod(items: RetentionItem[], quota: number, key: (d: Date) => string): Set<string> {
  const out = new Set<string>();
  if (quota <= 0) return out;
  const seen = new Set<string>();
  for (const item of items) {
    const k = key(new Date(item.at));
    if (seen.has(k)) continue;
    seen.add(k);
    out.add(item.id);
    if (seen.size >= quota) break;
  }
  return out;
}

export function evaluateRetention(policy: RetentionPolicyDto, versions: readonly RetentionItem[], now: number): RetentionOutcome {
  const items = [...versions].sort((a, b) => b.at - a.at);
  const kept = new Map<string, RetentionReason[]>();
  const deleted = new Map<string, DeletionCause>();
  const minKeep = Math.max(1, policy.minKeep);
  const add = (id: string, reason: RetentionReason) => {
    const list = kept.get(id);
    if (list) {
      if (!list.includes(reason)) list.push(reason);
    } else kept.set(id, [reason]);
  };

  if (!hasRules(policy)) {
    for (const v of items) add(v.id, v.pinned ? 'pinned' : 'noRules');
  } else {
    const gfs = policy.gfs;
    const daily = gfs ? newestPerPeriod(items, gfs.daily, dayKey) : new Set<string>();
    const weekly = gfs ? newestPerPeriod(items, gfs.weekly, isoWeekKey) : new Set<string>();
    const monthly = gfs ? newestPerPeriod(items, gfs.monthly, monthKey) : new Set<string>();
    const yearly = gfs ? newestPerPeriod(items, gfs.yearly, yearKey) : new Set<string>();
    const within = policy.keepWithinDays !== undefined ? now - policy.keepWithinDays * DAY_MS : null;
    items.forEach((v, i) => {
      if (v.pinned) add(v.id, 'pinned');
      if (i === 0) add(v.id, 'latest');
      if (policy.keepLast !== undefined && i < policy.keepLast) add(v.id, 'keepLast');
      if (within !== null && v.at > within) add(v.id, 'keepWithin');
      if (daily.has(v.id)) add(v.id, 'daily');
      if (weekly.has(v.id)) add(v.id, 'weekly');
      if (monthly.has(v.id)) add(v.id, 'monthly');
      if (yearly.has(v.id)) add(v.id, 'yearly');
    });
    // min_keep floor: the newest deleted versions come back.
    for (const v of items) {
      if (kept.size >= minKeep) break;
      if (!kept.has(v.id)) add(v.id, 'minKeep');
    }
    for (const v of items) if (!kept.has(v.id)) deleted.set(v.id, 'rules');
  }

  // Step 4: size quota, oldest first, never pinned, never the newest, never below min_keep.
  let keptBytes = items.reduce((sum, v) => sum + (kept.has(v.id) ? v.bytes : 0), 0);
  let quotaExceeded = false;
  if (policy.maxTotalBytes !== undefined && keptBytes > policy.maxTotalBytes) {
    const newestId = items[0]?.id;
    for (let i = items.length - 1; i >= 0 && keptBytes > policy.maxTotalBytes; i--) {
      const v = items[i];
      if (!v || !kept.has(v.id) || v.pinned || v.id === newestId) continue;
      if (kept.size <= minKeep) break;
      kept.delete(v.id);
      deleted.set(v.id, 'quota');
      keptBytes -= v.bytes;
    }
    quotaExceeded = keptBytes > policy.maxTotalBytes;
  }
  return { kept, deleted, keptBytes, quotaExceeded };
}

export interface SimulatedVersion {
  at: number;
  bytes: number;
  kept: boolean;
  reasons: RetentionReason[];
  cause?: DeletionCause;
}

/**
 * Replays retention after every successful copy (step 5: it only runs after a
 * correct run, so the order matters for GFS) and returns the final state: what
 * the last copy left (there is no pass in between copies, as in the backend).
 */
export function simulateRetention(
  policy: RetentionPolicyDto,
  copies: readonly { at: number; bytes: number; pinned?: boolean }[],
): { versions: SimulatedVersion[]; quotaExceeded: boolean } {
  const sorted = [...copies].sort((a, b) => a.at - b.at);
  const alive: RetentionItem[] = [];
  const causes = new Map<string, DeletionCause>();
  let final: RetentionOutcome | null = null;
  for (const [i, c] of sorted.entries()) {
    alive.push({ id: String(i), at: c.at, bytes: c.bytes, pinned: c.pinned ?? false });
    const outcome = evaluateRetention(policy, alive, c.at);
    for (const [id, cause] of outcome.deleted) causes.set(id, cause);
    for (let k = alive.length - 1; k >= 0; k--) if (outcome.deleted.has(alive[k]?.id ?? '')) alive.splice(k, 1);
    final = outcome;
  }
  const versions = sorted.map((c, i) => {
    const id = String(i);
    const reasons = final?.kept.get(id);
    return reasons
      ? { at: c.at, bytes: c.bytes, kept: true, reasons }
      : { at: c.at, bytes: c.bytes, kept: false, reasons: [], cause: causes.get(id) ?? 'rules' };
  });
  return { versions, quotaExceeded: final?.quotaExceeded ?? false };
}
