/**
 * The operations (SDD §10.8) over the bindings: notifications and the webhook, verification,
 * `RebuildCatalog` and the configuration XML. The backend DTOs have the same
 * shape as the UI ones (`lib/contracts-ops`), so the mappers mostly normalise
 * optional fields and enums the UI does not know.
 */
import type {
  AppNavigatePayload,
  AppNotificationPayload,
  ConfigCountsDto,
  ExportConfigRequestDto,
  ExportConfigResultDto,
  ImportItemDto,
  ImportPreviewDto,
  ImportRequestDto,
  ImportResultDto,
  NotificationKind,
  NotificationTargetDto,
  RebuildEntryDto,
  RebuildPreviewDto,
  RebuildResultDto,
  VersionIntegrityDto,
  WebhookTestDto,
} from '@/lib/contracts-ops';
import type { AccessKind, VersionStatus } from '@/lib/contracts';

/** What the backend sends (structurally the operations contract). */
export interface BOpsTarget {
  kind: string;
  alertId?: string;
  runId?: string;
  restoreId?: string;
  versionId?: string;
  serverId?: string;
}

const KINDS: readonly NotificationKind[] = ['runFailed', 'restoreFailed', 'lowSpace', 'hostKeyChanged', 'verificationFailed', 'runSucceeded'];
const STATUSES: readonly VersionStatus[] = ['available', 'missing', 'corrupt', 'deleted'];
const ACCESSES: readonly AccessKind[] = ['mysql', 'postgres', 'sftp', 'ftp', 'local'];

export function notificationTargetFromBackend(t: BOpsTarget | null | undefined): NotificationTargetDto | null {
  if (!t) return null;
  switch (t.kind) {
    case 'alert':
      return t.alertId ? { kind: 'alert', alertId: t.alertId } : null;
    case 'run':
      return t.runId ? { kind: 'run', runId: t.runId } : null;
    case 'restore':
      return t.restoreId ? { kind: 'restore', restoreId: t.restoreId } : null;
    case 'version':
      return t.versionId ? { kind: 'version', versionId: t.versionId } : null;
    case 'server':
      return t.serverId ? { kind: 'server', serverId: t.serverId } : null;
    case 'settings':
      return { kind: 'settings' };
    case 'updates':
      return { kind: 'updates' };
    case 'alerts':
      return { kind: 'alerts' };
    default:
      return null;
  }
}

export function appNotificationFromBackend(p: { kind: string; level: string; title: string; body: string; target: BOpsTarget | null }): AppNotificationPayload | null {
  const kind = KINDS.find((k) => k === p.kind);
  if (!kind) return null;
  const level = p.level === 'error' || p.level === 'warn' ? p.level : 'info';
  return { kind, level, title: p.title, body: p.body, target: notificationTargetFromBackend(p.target) };
}

export function appNavigateFromBackend(p: { target: BOpsTarget }): AppNavigatePayload | null {
  const target = notificationTargetFromBackend(p.target);
  return target ? { target } : null;
}

export function webhookTestFromBackend(r: { ok: boolean; status: number | null; error: string | null }): WebhookTestDto {
  return { ok: r.ok, status: r.status ?? null, error: r.error ?? null };
}

export function integrityFromBackend(r: { versionId: string; status: string; index: string; checkedAt: string }): VersionIntegrityDto {
  const index = r.index === 'ok' || r.index === 'repaired' || r.index === 'unrepairable' ? r.index : 'absent';
  return { versionId: r.versionId, status: STATUSES.find((s) => s === r.status) ?? 'available', index, checkedAt: r.checkedAt };
}

interface BRebuildEntry {
  file: string;
  planName: string | null;
  serverName: string | null;
  createdAt: string | null;
  storedBytes: number;
  source: string;
}

function rebuildEntry(e: BRebuildEntry): RebuildEntryDto {
  const source = e.source === 'index' || e.source === 'manifest' ? e.source : 'catalog';
  return { file: e.file, planName: e.planName ?? null, serverName: e.serverName ?? null, createdAt: e.createdAt ?? null, storedBytes: e.storedBytes, source };
}

export function rebuildPreviewFromBackend(p: {
  scanned: number;
  unchanged: number;
  toAdd: BRebuildEntry[];
  toMarkMissing: BRebuildEntry[];
  toRecover: BRebuildEntry[];
  unassigned: BRebuildEntry[];
  unreadable: { file: string; reason: string; locked: boolean }[];
}): RebuildPreviewDto {
  return {
    scanned: p.scanned,
    unchanged: p.unchanged,
    toAdd: p.toAdd.map(rebuildEntry),
    toMarkMissing: p.toMarkMissing.map(rebuildEntry),
    toRecover: p.toRecover.map(rebuildEntry),
    unassigned: p.unassigned.map(rebuildEntry),
    unreadable: p.unreadable.map((u) => ({ file: u.file, reason: u.reason, locked: u.locked })),
  };
}

export function rebuildResultFromBackend(r: RebuildResultDto): RebuildResultDto {
  return { added: r.added, markedMissing: r.markedMissing, recovered: r.recovered };
}

/** `ExportConfigInput` of the backend (same shape). */
export function exportConfigToBackend(req: ExportConfigRequestDto): ExportConfigRequestDto {
  return {
    selection: { ...req.selection },
    secrets: req.secrets.mode === 'encrypt' ? { mode: 'encrypt', password: req.secrets.password } : { mode: 'exclude' },
  };
}

export function exportConfigFromBackend(r: { path: string | null; counts: ConfigCountsDto }): ExportConfigResultDto {
  return { path: r.path ?? null, counts: { ...r.counts } };
}

interface BImportItem {
  key: string;
  kind: string;
  name: string;
  parent: string | null;
  status: string;
  existing: string | null;
  reason: string | null;
  secrets: number;
}

function importItem(i: BImportItem): ImportItemDto {
  const kind = i.kind === 'group' || i.kind === 'server' || i.kind === 'destination' || i.kind === 'task' ? i.kind : 'settings';
  const status = i.status === 'conflict' || i.status === 'invalid' ? i.status : 'new';
  return { key: i.key, kind, name: i.name, parent: i.parent ?? null, status, existing: i.existing ?? null, reason: i.reason ?? null, secrets: i.secrets };
}

export function importPreviewFromBackend(p: {
  formatVersion: number;
  exportedAt: string | null;
  appVersion: string | null;
  encrypted: boolean;
  needsPassword: boolean;
  items: BImportItem[];
  counts: { new: number; conflicts: number; invalid: number };
}): ImportPreviewDto {
  return {
    formatVersion: p.formatVersion,
    exportedAt: p.exportedAt ?? null,
    appVersion: p.appVersion ?? null,
    encrypted: p.encrypted,
    needsPassword: p.needsPassword,
    items: p.items.map(importItem),
    counts: { ...p.counts },
  };
}

export function importConfigToBackend(req: ImportRequestDto): ImportRequestDto {
  return { xml: req.xml, password: req.password, decisions: req.decisions.map((d) => ({ ...d })), defaultAction: req.defaultAction };
}

export function importResultFromBackend(r: Omit<ImportResultDto, 'missingSecrets'> & { missingSecrets: { server: string; access: string }[] }): ImportResultDto {
  return {
    groups: { ...r.groups },
    servers: { ...r.servers },
    destinations: { ...r.destinations },
    tasks: { ...r.tasks },
    settings: r.settings,
    images: r.images,
    pausedTasks: r.pausedTasks,
    missingSecrets: r.missingSecrets.flatMap((m) => {
      const access = ACCESSES.find((a) => a === m.access);
      return access ? [{ server: m.server, access }] : [];
    }),
    missingDestinationSecrets: [...r.missingDestinationSecrets],
  };
}
