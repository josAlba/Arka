/**
 * Restores (SDD §6.12, §14.9): `GetRestorePlan`, `GetVersionContents`, `PreviewRestore`,
 * `StartRestore`, `ListRestores`, `GetRestoreDetail` and the `restore://*` events.
 * The shapes match the bindings; the mappers drop `null`s, keep the lanes and the phases in
 * order and narrow the free-form strings (phase outcome) to the contract unions.
 */
import type {
  PreviewRestore,
  RestoreDetailDto as BRestoreDetailDto,
  RestoreItemDto as BRestoreItemDto,
  RestoreItemInput,
  RestorePhaseRecordDto as BRestorePhaseRecordDto,
  RestorePlanDto as BRestorePlanDto,
  RestorePreviewDto as BRestorePreviewDto,
  RestoreProgressPayload,
  RestoreStatePayload,
  RestoreSummaryDto as BRestoreSummaryDto,
  RestoreTargetDto as BRestoreTargetDto,
  StartRestore,
  VersionContentsDto as BVersionContentsDto,
} from '@/bindings';
import type {
  RestoreDetailDto,
  RestoreItemDto,
  RestoreItemInputDto,
  RestorePhaseRecordDto,
  RestorePlanDto,
  RestorePreviewDto,
  RestorePreviewRequestDto,
  RestoreProgressDto,
  RestoreStateEvent,
  RestoreSummaryDto,
  RestoreTargetDto,
  StartRestoreDto,
  VersionContentsDto,
} from '@/lib/contracts';
import { dropNulls, some } from './common';

const ms = (iso: string) => Date.parse(iso);

export function restorePlanFromBackend(p: BRestorePlanDto): RestorePlanDto {
  const plan = dropNulls(p);
  return {
    ...plan,
    // Oldest first in every lane (the timeline places them left to right).
    lanes: plan.lanes.map((l) => ({ ...l, versions: [...l.versions].sort((a, b) => ms(a.createdAt) - ms(b.createdAt)) })),
  };
}

export function versionContentsFromBackend(c: BVersionContentsDto): VersionContentsDto {
  const out = dropNulls(c);
  // Folders first, then by name (the tree reads like the Finder).
  return { ...out, entries: [...out.entries].sort((a, b) => Number(b.isDir) - Number(a.isDir) || a.name.localeCompare(b.name)) };
}

function itemInputToBackend(i: RestoreItemInputDto): RestoreItemInput {
  const t = i.target;
  switch (t.kind) {
    case 'database':
      return {
        versionId: i.versionId,
        target: {
          kind: 'database',
          serverId: t.serverId,
          access: t.access ?? null,
          database: t.database.trim(),
          mode: t.mode,
          confirmedName: t.mode === 'replaceExisting' ? (t.confirmedName ?? null) : null,
          tables: t.tables && t.tables.length > 0 ? t.tables : null,
          ...(t.file ? { file: t.file.trim() } : {}),
        },
      };
    case 'localFolder':
      return { versionId: i.versionId, target: { kind: 'localFolder', path: t.path.trim(), conflict: t.conflict, subset: t.subset } };
    case 'serverFiles':
      return {
        versionId: i.versionId,
        target: { kind: 'serverFiles', serverId: t.serverId, access: t.access, root: t.root.trim(), conflict: t.conflict, subset: t.subset },
      };
  }
}

export function previewRestoreToBackend(req: RestorePreviewRequestDto): PreviewRestore {
  return { items: req.items.map(itemInputToBackend), safetyBackup: req.safetyBackup };
}

export function startRestoreToBackend(req: StartRestoreDto): StartRestore {
  return { items: req.items.map(itemInputToBackend), pointInTime: req.pointInTime ?? null, safetyBackup: req.safetyBackup };
}

export function restorePreviewFromBackend(p: BRestorePreviewDto): RestorePreviewDto {
  const out = dropNulls(p);
  return { ...out, items: [...out.items].sort((a, b) => a.index - b.index) };
}

export function restoreSummaryFromBackend(s: BRestoreSummaryDto): RestoreSummaryDto {
  return dropNulls(s);
}

function targetFromBackend(t: BRestoreTargetDto): RestoreTargetDto {
  return dropNulls(t);
}

/** `'completed' | 'failed' | 'cancelled'`; anything else (or absent) = still running. */
export function restorePhaseOutcome(outcome: string | null | undefined): RestorePhaseRecordDto['outcome'] {
  return outcome === 'completed' || outcome === 'failed' || outcome === 'cancelled' ? outcome : undefined;
}

function phaseFromBackend(p: BRestorePhaseRecordDto): RestorePhaseRecordDto {
  const outcome = restorePhaseOutcome(p.outcome);
  return {
    phase: p.phase,
    startedAt: p.startedAt,
    ...some('finishedAt', p.finishedAt),
    bytes: p.bytes,
    items: p.items,
    ...(outcome ? { outcome } : {}),
  };
}

function itemFromBackend(i: BRestoreItemDto): RestoreItemDto {
  return {
    id: i.id,
    versionId: i.versionId,
    versionFile: i.versionFile,
    versionCreatedAt: i.versionCreatedAt,
    kind: i.kind,
    planId: i.planId,
    planName: i.planName,
    target: targetFromBackend(i.target),
    ...some('resourcePlanId', i.resourcePlanId),
    state: i.state,
    ...some('phase', i.phase),
    phases: [...i.phases].sort((a, b) => ms(a.startedAt) - ms(b.startedAt)).map(phaseFromBackend),
    ...(i.error ? { error: { kind: i.error.kind, code: i.error.code, message: i.error.message } } : {}),
    warnings: i.warnings,
    restoredItems: i.restoredItems,
    restoredBytes: i.restoredBytes,
    skipped: i.skipped,
    ...some('durationMs', i.durationMs),
  };
}

/** The database item first (it runs first on its server), then in request order. */
export function restoreDetailFromBackend(d: BRestoreDetailDto): RestoreDetailDto {
  const items = d.items.map(itemFromBackend);
  return {
    summary: restoreSummaryFromBackend(d.summary),
    items: [...items].sort((a, b) => Number(a.kind === 'files') - Number(b.kind === 'files')),
    safetyBackup: { enabled: d.safetyBackup.enabled, runIds: [...d.safetyBackup.runIds], versionIds: [...d.safetyBackup.versionIds] },
    logPath: d.logPath,
    log: d.log.map((l) => ({ ts: l.ts, level: l.level, message: l.message })),
  };
}

export function restoreProgressFromBackend(p: RestoreProgressPayload): RestoreProgressDto[] {
  return dropNulls(p);
}

export function restoreStateFromBackend(p: RestoreStatePayload): RestoreStateEvent {
  return dropNulls(p);
}
