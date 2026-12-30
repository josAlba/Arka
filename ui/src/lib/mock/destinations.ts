/**
 * The destinations in the browser (SDD §6.11, §10.6): Este Mac, a pen drive with a
 * copy waiting, a NAS reached by SFTP that is not answering and an unknown pen drive mounted
 * right now. It decorates the read models of the engine (schematic, tasks, Registro) with the
 * destinations of each task and the copies of each version, and plays the deliveries of the
 * synchronizer (`destination://progress`).
 */
import { platformWording } from '@/lib/platform';
import type { DedupRepositoryDto } from '@/bindings';
import type { PageDto, PlanDto, PlanTargetDto, SchematicDto, VersionDto } from '../contracts';
import {
  THIS_MAC_DESTINATION,
  type DestinationQuotaDto,
  type DestinationTransferDto,
  type QuotaPreviewDto,
  type TransferPreviewDto,
  type TransferProgressDto,
  type TransferRequest,
  type DeliveryProgressDto,
  type DestinationDetailDto,
  type DestinationDraft,
  type DestinationDto,
  type DestinationKindDto,
  type DestinationListingDto,
  type DestinationLocationDraft,
  type DestinationTestDto,
  type EjectReportDto,
  type VersionCopyDto,
  type VolumeDto,
  type VolumeLocationDto,
  type Credential,
  type DestinationAdviceDto,
  type DestinationSpeedDto,
  type RecoveryKeyDto,
  type RecoverySnapshotDto,
  type RecoverySourceDto,
  type RecoverySourceInput,
} from '../contracts-destinations';
import { BackendError } from '../errors';
import { Emitter } from './emitter';

const GB = 1_000_000_000;
const HOUR = 3_600_000;
const DAY = 24 * HOUR;

export const USB_ID = 'dest-usb-azul';
export const NAS_ID = 'dest-nas-oficina';
export const USB_UUID = '1234-ABCD';
export const UNKNOWN_UUID = '5E7F-0A21';
export const FOTOS_UUID = 'F0705';
/** The password of the encrypted destinations of the story (mock only). */
export const MOCK_ENCRYPTION_PASSWORD = 'Tr3s-Tigres-Tristes-2026';
/** The 24 words the mock hands out (a fixed BIP-39 style sheet). */
export const MOCK_RECOVERY_WORDS = [
  'tribu', 'lince', 'arena', 'faro', 'nube', 'ancla', 'brisa', 'cobre',
  'duna', 'coral', 'fresa', 'gato', 'hielo', 'isla', 'jade', 'kilo',
  'lago', 'menta', 'nieve', 'olivo', 'pino', 'quinta', 'roble', 'salvia',
];
/** The repository of Arka found on the KINGSTON pen drive ("Recuperar desde mis copias"). */
export const RECOVERY_ROOT = 'Copias/Arka';

/** The encryption of a mock destination (only what the backend keeps, plus the secrets the mock checks). */
interface MockCrypto {
  password: string;
  recovery: string;
  keyId: string;
  previous: number;
  enabledAt: string;
  unlocked: boolean;
  remembered: boolean;
}

/** A recipient that looks like `age1…` from a key id. */
function recipientOf(keyId: string): string {
  return `age1${keyId.repeat(4).slice(0, 58)}`;
}

/** Normalises a typed recovery key like the backend. */
function normalizeWords(raw: string): string {
  return raw
    .split(/[\s,-]+/u)
    .filter(Boolean)
    .map((w) => w.toLowerCase())
    .join(' ');
}

/** The strength scale of the domain (`password_strength`), for the backend check of the mock. */
function weak(password: string): boolean {
  const chars = [...password];
  if (chars.length < 12) return true;
  const unique = new Set(chars).size;
  if (unique * 3 < chars.length || unique < 5) return true;
  const classes = [/\p{Ll}/u, /\p{Lu}/u, /[0-9]/, /[^\p{L}\p{N}]/u].filter((r) => r.test(password)).length;
  return !(chars.length >= 16 || classes >= 3);
}

/** Speed stats of the story (SDD §6.11.1), relative to the start of the mock. */
function speedOf(id: string, now: number): DestinationSpeedDto {
  const at = (h: number) => new Date(now - h * HOUR).toISOString();
  switch (id) {
    case THIS_MAC_DESTINATION:
      return { tier: 'lightning', writeBps: 1_180_000_000, readBps: 1_650_000_000, openMs: 2, samples: 10, measuredAt: at(2), availabilityPermille: 1000, successPermille: 1000, degraded: false };
    case USB_ID:
      return { tier: 'normal', writeBps: 38_000_000, readBps: 92_000_000, openMs: 14, samples: 8, measuredAt: at(26), availabilityPermille: 410, successPermille: 960, degraded: true };
    case NAS_ID:
      return { tier: 'turtle', writeBps: 3_400_000, readBps: 6_100_000, openMs: 180, samples: 6, measuredAt: at(72), availabilityPermille: 620, successPermille: 880, degraded: false };
    default:
      return { samples: 0, degraded: false };
  }
}

interface Stored {
  dto: DestinationDto;
  /** Copies waiting for it, by version. */
  pending: Set<string>;
  /** Copies delivered later by the synchronizer (by version). */
  delivered: Set<string>;
}

function group(kind: DestinationKindDto): DestinationDto['group'] {
  switch (kind) {
    case 'thisMac':
      return 'thisMac';
    case 'externalDisk':
    case 'usbStick':
      return 'drives';
    case 's3Compatible':
      return 'cloud';
    default:
      return 'network';
  }
}

function base(id: string, name: string, kind: DestinationKindDto, location: DestinationDto['location'], now: number): DestinationDto {
  return {
    id,
    name,
    kind,
    group: group(kind),
    location,
    status: 'connected',
    statusSince: new Date(now - 2 * HOUR).toISOString(),
    enabled: true,
    isDefault: id === THIS_MAC_DESTINATION,
    encrypted: false,
    speed: speedOf(id, now),
    spaceLevel: 'ok',
    usedByArka: 0,
    versions: 0,
    pending: 0,
    failed: 0,
    plans: 0,
    primaryOf: 0,
    lineState: 'healthy',
    mounted: true,
    quotaExceeded: false,
  };
}

const FAT32_MAX = 4_294_967_295;

export class MockDestinations {
  readonly progress = new Emitter<DeliveryProgressDto[]>();
  readonly transferProgress = new Emitter<TransferProgressDto[]>();
  private transfers: DestinationTransferDto[] = [];
  private transferTimers = new Map<string, ReturnType<typeof setInterval>>();
  private readonly items = new Map<string, Stored>();
  private volumes: VolumeDto[] = [];
  private readonly targets = new Map<string, PlanTargetDto[]>();
  private seq = 0;
  /** Encryption per destination (SDD §16.1). */
  private readonly crypto = new Map<string, MockCrypto>();
  /** Versions whose copy in Este Mac is gone (the pen drive copy is the only one left). */
  private readonly macMissing = new Set<string>();
  /** Destinations compacted in this session: their garbage is gone (SDD §10.16). */
  private readonly compacted = new Set<string>();
  /** "Recuperar desde mis copias" opened a source and read its snapshot: the next rebuild adds its versions. */
  recoveryPending = false;
  /** The configuration snapshot of the recovery source (set by the backend facade). */
  snapshotXml: () => string = () => '';
  /** Versions described by the catalog of the recovery source. */
  snapshotVersions = 0;
  private readonly startedAt: number;

  constructor(
    private readonly invalidate: (keys: string[][]) => void,
    now: number,
    seeded: boolean,
  ) {
    this.startedAt = now;
    const mac = base(THIS_MAC_DESTINATION, platformWording('Este Mac'), 'thisMac', { kind: 'thisMac', root: '', plainFtp: false, pathStyle: false }, now);
    this.items.set(mac.id, { dto: mac, pending: new Set(), delivered: new Set() });
    this.volumes.push({
      uuid: 'SYSTEM-0001',
      name: 'Macintosh HD',
      mountPoint: '/',
      kind: 'internal',
      suggestedKind: 'externalDisk',
      fileSystem: 'apfs',
      totalBytes: 994 * GB,
      freeBytes: 612 * GB,
      readOnly: false,
      isSystem: true,
    });
    if (!seeded) return;
    const usb = base(USB_ID, 'Pendrive azul', 'usbStick', { kind: 'volume', volumeUuid: USB_UUID, root: 'Arka', plainFtp: false, pathStyle: false }, now);
    usb.totalBytes = 64 * GB;
    usb.freeBytes = 21 * GB;
    usb.fileSystem = 'exfat';
    usb.lastDeliveryAt = new Date(now - 26 * HOUR).toISOString();
    this.items.set(usb.id, { dto: usb, pending: new Set(), delivered: new Set() });
    // The pen drive encrypts its copies; Arka just started, so it is locked (SDD §16.1).
    this.crypto.set(USB_ID, {
      password: MOCK_ENCRYPTION_PASSWORD,
      recovery: MOCK_RECOVERY_WORDS.join(' '),
      keyId: 'ab12cd34ef567890',
      previous: 0,
      enabledAt: new Date(now - 30 * DAY).toISOString(),
      unlocked: false,
      remembered: false,
    });
    const nas = base(
      NAS_ID,
      'NAS oficina',
      'sftp',
      { kind: 'remote', root: '/volume1/arka', host: 'nas.oficina.lan', port: 22, user: 'arka', access: 'sftp', plainFtp: false, pathStyle: false },
      now,
    );
    nas.status = 'disconnected';
    nas.statusSince = new Date(now - 3 * DAY).toISOString();
    nas.mounted = false;
    nas.totalBytes = 4_000 * GB;
    nas.freeBytes = 2_900 * GB;
    nas.lastDeliveryAt = new Date(now - 3 * DAY).toISOString();
    this.items.set(nas.id, { dto: nas, pending: new Set(), delivered: new Set() });
    this.volumes.push(
      this.volume(USB_UUID, 'Pendrive azul', 'removable', 'exfat', 64, 21, USB_ID),
      this.volume(UNKNOWN_UUID, 'KINGSTON', 'removable', 'fat32', 32, 30),
    );
    this.targets.set('plan-shop', [
      { destinationId: THIS_MAC_DESTINATION, role: 'primary' },
      { destinationId: USB_ID, role: 'copy', retention: { keepLast: 4, minKeep: 1 } },
      { destinationId: NAS_ID, role: 'copy' },
    ]);
    this.targets.set('plan-www', [
      { destinationId: THIS_MAC_DESTINATION, role: 'primary' },
      { destinationId: USB_ID, role: 'copy' },
    ]);
  }

  private volume(uuid: string, name: string, kind: VolumeDto['kind'], fs: string, total: number, free: number, destinationId?: string): VolumeDto {
    return {
      uuid,
      name,
      mountPoint: `/Volumes/${name}`,
      kind,
      suggestedKind: kind === 'removable' ? 'usbStick' : kind === 'network' ? 'networkShare' : 'externalDisk',
      fileSystem: fs,
      totalBytes: total * GB,
      freeBytes: free * GB,
      readOnly: false,
      isSystem: false,
      ...(fs === 'fat32' ? { maxFileBytes: 4_294_967_295 } : {}),
      ...(destinationId ? { destinationId } : {}),
    };
  }

  // --- Decoration of the engine's read models -----------------------------------------

  targetsOf(planId: string): PlanTargetDto[] | undefined {
    return this.targets.get(planId);
  }

  setTargets(planId: string, targets: PlanTargetDto[] | undefined): void {
    if (!targets || targets.length === 0) return;
    for (const t of targets) if (!this.items.has(t.destinationId)) throw new BackendError('invalid_targets', 'errors.validation.invalidTargets');
    if (targets.filter((t) => t.role === 'primary').length !== 1) throw new BackendError('invalid_targets', 'errors.validation.invalidTargets');
    this.targets.set(planId, targets.map((t) => ({ ...t })));
    this.invalidate([['destinations'], ['schematic'], ['plans']]);
  }

  /** The state of a copy of `version` in a destination of its task. */
  private copyState(version: VersionDto, newest: boolean, destinationId: string, role: 'primary' | 'copy'): VersionCopyDto['state'] {
    if (version.status === 'deleted') return 'deleted';
    const stored = this.items.get(destinationId);
    if (stored?.delivered.has(version.id)) return 'available';
    if (destinationId === THIS_MAC_DESTINATION && this.macMissing.has(version.id) && version.status === 'available') return 'missing';
    if (role === 'primary') return version.status;
    if (destinationId === NAS_ID) return newest ? 'pending' : 'available';
    if (destinationId === USB_ID && newest && !stored?.delivered.has(version.id)) return 'pending';
    return 'available';
  }

  /**
   * `GetDedupRepository`: the incremental versions available here. The physical space is the
   * first full copy of each task (its largest version, compressed) plus what every other one
   * added; the deleted ones leave a little garbage behind until the next compaction.
   */
  dedupRepository(id: string, versions: readonly VersionDto[], plans: readonly { id: string; name: string }[]): DedupRepositoryDto | null {
    const d = this.items.get(id)?.dto;
    if (!d) return null;
    const readable = d.status === 'connected';
    const newestByPlan = new Map<string, VersionDto>();
    for (const v of versions) {
      const cur = newestByPlan.get(v.planId);
      if (v.status !== 'deleted' && (!cur || v.createdAt > cur.createdAt)) newestByPlan.set(v.planId, v);
    }
    const here = versions.filter((v) => {
      if (v.format !== 'dedup' || v.status === 'deleted') return false;
      const t = (this.targets.get(v.planId) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }]).find((x) => x.destinationId === id);
      return t !== undefined && this.copyState(v, newestByPlan.get(v.planId)?.id === v.id, id, t.role) === 'available';
    });
    if (here.length === 0) return null;
    const byPlan = new Map<string, VersionDto[]>();
    for (const v of here) byPlan.set(v.planId, [...(byPlan.get(v.planId) ?? []), v]);
    const deleted = versions.filter((v) => v.format === 'dedup' && v.status === 'deleted');
    const rows = [...byPlan].map(([planId, vs]) => {
      const largest = Math.max(...vs.map((v) => v.originalSize));
      const attributed = Math.round(largest * 0.66) + vs.reduce((s, v) => s + v.storedSize, 0);
      return {
        planId,
        planName: plans.find((p) => p.id === planId)?.name ?? planId,
        attributedBytes: readable ? attributed : null,
        logicalBytes: vs.reduce((s, v) => s + v.originalSize, 0),
        versions: vs.length,
      };
    });
    rows.sort((a, b) => (b.attributedBytes ?? 0) - (a.attributedBytes ?? 0) || b.logicalBytes - a.logicalBytes);
    const garbage = this.compacted.has(id) ? 0 : deleted.reduce((s, v) => s + Math.round(v.storedSize * 0.8), 0);
    return {
      physicalBytes: readable ? rows.reduce((s, r) => s + (r.attributedBytes ?? 0), 0) + garbage : null,
      logicalBytes: rows.reduce((s, r) => s + r.logicalBytes, 0),
      garbageBytes: readable ? garbage : null,
      versions: here.length,
      plans: rows,
    };
  }

  /** "Compactar ahora": frees the garbage of the repository. */
  compact(id: string): void {
    if (!this.items.has(id)) throw new BackendError('not_found');
    this.compacted.add(id);
    this.invalidate([['destinations'], ['destination', id], ['dedupRepository', id]]);
  }

  decorateVersions(page: PageDto<VersionDto>, all: readonly VersionDto[]): PageDto<VersionDto> {
    const newestByPlan = new Map<string, string>();
    for (const v of all) {
      if (v.status === 'deleted') continue;
      const cur = newestByPlan.get(v.planId);
      const curV = cur ? all.find((x) => x.id === cur) : undefined;
      if (!curV || v.createdAt > curV.createdAt) newestByPlan.set(v.planId, v.id);
    }
    return { ...page, items: page.items.map((v) => this.decorateVersion(v, newestByPlan.get(v.planId) === v.id)) };
  }

  private decorateVersion(v: VersionDto, newest: boolean): VersionDto {
    const targets = this.targets.get(v.planId) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }];
    const copies: VersionCopyDto[] = targets.map((t) => {
      const d = this.items.get(t.destinationId)?.dto;
      const state = this.copyState(v, newest, t.destinationId, t.role);
      return {
        destinationId: t.destinationId,
        destinationName: d?.name ?? '—',
        kind: d?.kind ?? 'thisMac',
        role: t.role,
        state,
        ...(state === 'available' ? { storedBytes: v.storedSize, storedAt: v.createdAt } : {}),
        ...(state === 'pending' ? { pendingSince: v.createdAt } : {}),
        encrypted: this.crypto.has(t.destinationId) && state !== 'pending',
      };
    });
    return { ...v, copies };
  }

  /** Counts of every destination from the copies of the versions of the engine. */
  private refreshCounts(versions: readonly VersionDto[], plans: readonly { id: string }[]): void {
    const newest = new Map<string, VersionDto>();
    for (const v of versions) {
      if (v.status === 'deleted') continue;
      const cur = newest.get(v.planId);
      if (!cur || v.createdAt > cur.createdAt) newest.set(v.planId, v);
    }
    for (const stored of this.items.values()) {
      const d = stored.dto;
      d.versions = 0;
      d.usedByArka = 0;
      d.pending = 0;
      d.plans = 0;
      d.primaryOf = 0;
    }
    for (const p of plans) {
      const targets = this.targets.get(p.id) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }];
      for (const t of targets) {
        const d = this.items.get(t.destinationId)?.dto;
        if (!d) continue;
        d.plans += 1;
        if (t.role === 'primary') d.primaryOf += 1;
      }
    }
    for (const v of versions) {
      if (v.status === 'deleted') continue;
      const targets = this.targets.get(v.planId) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }];
      for (const t of targets) {
        const d = this.items.get(t.destinationId)?.dto;
        if (!d) continue;
        const state = this.copyState(v, newest.get(v.planId)?.id === v.id, t.destinationId, t.role);
        if (state === 'available') {
          d.versions += 1;
          d.usedByArka += v.storedSize;
        } else if (state === 'pending') d.pending += 1;
      }
    }
    for (const { dto: d } of this.items.values()) {
      const q = d.quota;
      d.quotaExceeded = q !== undefined && d.usedByArka > q.maxBytes;
      if (q) d.spaceLevel = d.usedByArka >= q.maxBytes ? 'critical' : d.usedByArka >= (q.maxBytes * q.warnAtPercent) / 100 ? 'low' : 'ok';
      const active = this.transfers.find((t) => isOpen(t) && t.state !== 'failed' && (t.fromId === d.id || t.toId === d.id));
      if (active) d.transferId = active.id;
      else delete d.transferId;
      d.lineState = !d.enabled
        ? 'disabled'
        : !d.mounted
          ? 'offline'
          : d.failed > 0 || d.status === 'unavailable'
            ? 'error'
            : d.spaceLevel === 'low' || d.spaceLevel === 'critical'
              ? 'warning'
              : d.pending > 0
                ? 'pending'
                : 'healthy';
    }
  }

  list(versions: readonly VersionDto[], plans: readonly { id: string }[], local?: SchematicDto['localNode']): DestinationDto[] {
    this.refreshCounts(versions, plans);
    const mac = this.items.get(THIS_MAC_DESTINATION)?.dto;
    if (mac && local) {
      mac.totalBytes = local.totalBytes;
      mac.freeBytes = local.freeBytes;
      mac.mounted = local.mounted;
    }
    for (const { dto } of this.items.values()) {
      const c = this.crypto.get(dto.id);
      dto.encrypted = c !== undefined;
      if (c) {
        dto.encryption = {
          keyId: c.keyId,
          recipient: recipientOf(c.keyId),
          enabledAt: c.enabledAt,
          previousKeys: c.previous,
          unlocked: c.unlocked,
          remembered: c.remembered,
        };
      } else delete dto.encryption;
    }
    return structuredClone([...this.items.values()].map((s) => s.dto));
  }

  decorateSchematic(dto: SchematicDto, versions: readonly VersionDto[], plans: readonly PlanDto[] = []): SchematicDto {
    const destinations = this.list(versions, dto.resources, dto.localNode);
    const resources = dto.resources.map((r) => {
      const targets = this.targets.get(r.id);
      let out = targets && targets.length > 0 ? { ...r, targets: targets.map((t) => ({ destinationId: t.destinationId, role: t.role })) } : r;
      // A source on a removable volume (SDD §6.3.1): absent → «Sin conexión», not a failure.
      const plan = plans.find((p) => p.id === r.id);
      const volume = plan?.source.kind === 'files' ? plan.source.volume : undefined;
      if (plan && volume) {
        const mounted = this.volumes.some((v) => v.uuid === volume.uuid);
        out = {
          ...out,
          sourceVolume: { label: volume.label, mounted, whenConnected: plan.schedule.kind === 'whenConnected' },
          ...(!mounted && r.enabled && r.lineState !== 'copying' ? { lineState: 'offline' as const } : {}),
        };
      }
      return out;
    });
    return { ...dto, resources, destinations };
  }

  decoratePlans(plans: PlanDto[]): PlanDto[] {
    return plans.map((p) => {
      const targets = this.targets.get(p.id);
      return targets ? { ...p, targets: structuredClone(targets) } : p;
    });
  }

  // --- Queries -------------------------------------------------------------------------

  detail(id: string, versions: readonly VersionDto[], plans: readonly PlanDto[]): DestinationDetailDto {
    const destination = this.list(versions, plans).find((d) => d.id === id);
    if (!destination) throw new BackendError('not_found');
    const usage = plans
      .map((p) => {
        const t = (this.targets.get(p.id) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }]).find((x) => x.destinationId === id);
        if (!t) return null;
        const own = versions.filter((v) => v.planId === p.id && v.status !== 'deleted');
        return {
          planId: p.id,
          planName: p.name,
          serverName: p.serverName,
          role: t.role,
          versions: own.length,
          bytes: own.reduce((s, v) => s + v.storedSize, 0),
          pending: 0,
          retentionLabel: t.retention ? `Últimas ${t.retention.keepLast ?? '—'}` : 'La de la tarea',
        };
      })
      .filter((u): u is NonNullable<typeof u> => u !== null);
    const decorated = this.decorateVersions({ items: [...versions], total: versions.length, offset: 0 }, versions).items;
    const pending = decorated
      .flatMap((v) => (v.copies ?? []).filter((c) => c.destinationId === id && c.state === 'pending').map((c) => ({ v, c })))
      .map(({ v, c }) => ({
        versionId: v.id,
        planId: v.planId,
        planName: v.planName,
        createdAt: v.createdAt,
        ...(c.pendingSince ? { pendingSince: c.pendingSince } : {}),
        bytes: v.storedSize,
        state: 'pending',
      }));
    for (const u of usage) u.pending = pending.filter((p) => p.planId === u.planId).length;
    const uuid = destination.location.volumeUuid;
    const volume = uuid ? this.volumes.find((v) => v.uuid === uuid) : undefined;
    return structuredClone({ destination, plans: usage, pending, ...(volume ? { volume } : {}) });
  }

  detect(): VolumeDto[] {
    return structuredClone(this.volumes);
  }

  browse(path: string): DestinationListingDto {
    const base = path.replace(/\/+$/, '');
    const names = base === '' ? ['Arka', 'Copias', 'Fotos'] : ['2026', 'Proyectos'];
    return {
      path,
      entries: names.map((name) => ({
        name,
        path: base === '' ? name : `${base}/${name}`,
        isDir: true,
        isRepository: name === 'Arka',
      })),
    };
  }

  locate(path: string): VolumeLocationDto {
    const match = /^\/Volumes\/([^/]+)\/?(.*)$/.exec(path.trim());
    if (!match) return { relativeRoot: '', removable: false };
    const name = match[1] ?? '';
    const known = this.volumes.find((v) => v.name === name);
    const volume = known ?? this.volume(name === 'FOTOS' ? FOTOS_UUID : `VOL-${name.toUpperCase()}`, name, 'removable', 'exfat', 128, 64);
    return { volume: structuredClone(volume), relativeRoot: (match[2] ?? '').replace(/\/+$/, ''), removable: true };
  }

  // --- Commands ------------------------------------------------------------------------

  private uniqueName(name: string, except?: string): void {
    const key = name.trim().toLowerCase();
    if (!key) throw new BackendError('invalid_input');
    for (const s of this.items.values()) if (s.dto.id !== except && s.dto.name.toLowerCase() === key) throw new BackendError('name_taken');
  }

  private locationDto(l: DestinationLocationDraft): DestinationDto['location'] {
    switch (l.type) {
      case 'thisMac':
        return { kind: 'thisMac', root: '', plainFtp: false, pathStyle: false };
      case 'volume':
        return { kind: 'volume', volumeUuid: l.volumeUuid, root: l.root, ...(l.share ? { share: l.share } : {}), plainFtp: false, pathStyle: false };
      case 'remote':
        return {
          kind: 'remote',
          root: l.root,
          host: l.host,
          port: l.access.port ?? (l.access.kind === 'sftp' ? 22 : 21),
          user: l.access.user,
          access: l.access.kind,
          plainFtp: l.access.kind === 'ftp' && (l.access.security ?? 'plain') === 'plain',
          pathStyle: false,
        };
      case 's3': {
        const endpoint = l.endpoint ?? `https://s3.${l.region}.amazonaws.com`;
        return {
          kind: 's3',
          root: l.prefix,
          host: endpoint.replace(/^https?:\/\//, '').split('/')[0] ?? '',
          user: l.accessKey,
          provider: l.provider,
          ...(l.endpoint ? { endpoint: l.endpoint } : {}),
          region: l.region,
          bucket: l.bucket,
          pathStyle: l.pathStyle,
          plainFtp: false,
        };
      }
      case 'webDav':
        return { kind: 'webDav', root: l.root, host: l.url.replace(/^https?:\/\//, '').split('/')[0] ?? '', user: l.user, url: l.url.replace(/\/+$/, ''), pathStyle: false, plainFtp: false };
    }
  }

  add(name: string, draft: DestinationDraft, now: number): string {
    this.uniqueName(name);
    if (draft.kind === 'thisMac') throw new BackendError('invalid_input');
    const id = `dest-${++this.seq}-${now}`;
    const dto = base(id, name.trim(), draft.kind, this.locationDto(draft.location), now);
    if (draft.location.type === 'volume') {
      const uuid = draft.location.volumeUuid;
      const vol = this.volumes.find((v) => v.uuid === uuid);
      if (vol?.readOnly) throw new BackendError('unavailable');
      dto.mounted = vol !== undefined;
      dto.status = vol ? 'connected' : 'unknown';
      if (vol) {
        vol.destinationId = id;
        dto.totalBytes = vol.totalBytes;
        dto.freeBytes = vol.freeBytes;
        dto.fileSystem = vol.fileSystem;
      }
    }
    if (draft.location.type === 's3' || draft.location.type === 'webDav') {
      const secret = draft.location.type === 's3' ? draft.location.secretKey : draft.location.password;
      if (!secret) throw new BackendError('invalid_input');
      // Object storage reports no free space: the maximum space is what limits it.
      if (draft.location.type === 'webDav') {
        dto.totalBytes = 1_000 * GB;
        dto.freeBytes = 640 * GB;
      }
    }
    if (draft.location.type === 'remote') {
      // The confirmed key travels with the draft (TOFU); without it an SFTP server is refused.
      const presented = mockHostKey(draft.location.host);
      if (draft.location.access.kind === 'sftp' && draft.location.hostKey !== presented) throw new BackendError('host_key_unknown');
      this.trusted.add(id);
    }
    this.items.set(id, { dto, pending: new Set(), delivered: new Set() });
    this.invalidate([['destinations'], ['schematic'], ['activity']]);
    return id;
  }

  update(id: string, name: string, kind: DestinationKindDto): void {
    const stored = this.items.get(id);
    if (!stored) throw new BackendError('not_found');
    this.uniqueName(name, id);
    stored.dto.name = name.trim();
    if (!stored.dto.isDefault) {
      stored.dto.kind = kind;
      stored.dto.group = group(kind);
    }
    this.invalidate([['destinations'], ['schematic'], ['versions']]);
  }

  remove(id: string): void {
    const stored = this.items.get(id);
    if (!stored) throw new BackendError('not_found');
    if (stored.dto.isDefault) throw new BackendError('default_destination', 'errors.validation.defaultDestination');
    const used = [...this.targets.values()].filter((ts) => ts.some((t) => t.destinationId === id)).length;
    if (used > 0) throw new BackendError('destination_in_use', 'errors.validation.destinationInUse');
    this.items.delete(id);
    for (const v of this.volumes) if (v.destinationId === id) delete v.destinationId;
    this.invalidate([['destinations'], ['schematic']]);
  }

  /** Saved remote destinations whose host key the user confirmed. */
  private trusted = new Set<string>();

  trust(id: string, fingerprint: string): void {
    const d = this.items.get(id)?.dto;
    if (!d?.location.host) throw new BackendError('not_found');
    if (fingerprint !== mockHostKey(d.location.host)) throw new BackendError('invalid_input');
    this.trusted.add(id);
  }

  test(target: { destinationId: string } | { draft: DestinationDraft }, measure = false): DestinationTestDto {
    const result = this.testInner(target);
    if (!measure || !result.ok) return result;
    // The quick measure (64 MB, 16 MB remote): the tier of the destination, or "Normal".
    const id = 'destinationId' in target ? target.destinationId : undefined;
    const known = id ? this.items.get(id)?.dto.speed : undefined;
    const remoteKinds = ['remote', 's3', 'webDav'];
    const remote = 'draft' in target ? remoteKinds.includes(target.draft.location.type) : remoteKinds.includes(this.items.get(id ?? '')?.dto.location.kind ?? '');
    const writeBps = known?.writeBps ?? (remote ? 9_000_000 : 64_000_000);
    const readBps = known?.readBps ?? (remote ? 14_000_000 : 120_000_000);
    if (id) {
      const d = this.items.get(id)?.dto;
      if (d && !d.speed.tier) {
        d.speed = { ...d.speed, tier: tierOf(writeBps), writeBps, readBps, samples: 1, measuredAt: new Date().toISOString() };
        this.invalidate([['destinations'], ['schematic']]);
      }
    }
    return { ...result, writeBps, readBps, speedTier: tierOf(writeBps) };
  }

  private testInner(target: { destinationId: string } | { draft: DestinationDraft }): DestinationTestDto {
    if ('destinationId' in target) {
      const d = this.items.get(target.destinationId)?.dto;
      if (!d) throw new BackendError('not_found');
      const host = d.location.host;
      if (host && d.location.access === 'sftp' && !this.trusted.has(d.id) && d.id !== NAS_ID) {
        return { ok: false, code: 'hostKeyUnknown', message: 'Huella sin confirmar', hostKey: mockHostKey(host) };
      }
      if (!d.mounted) return { ok: false, code: 'disconnected', message: `${d.name} no está conectado` };
      return { ok: true, ...(d.totalBytes !== undefined ? { totalBytes: d.totalBytes } : {}), ...(d.freeBytes !== undefined ? { freeBytes: d.freeBytes } : {}), ...(d.fileSystem ? { fileSystem: d.fileSystem } : {}), latencyMs: 12 };
    }
    const l = target.draft.location;
    if (l.type === 'volume') {
      const vol = this.volumes.find((v) => v.uuid === l.volumeUuid);
      if (!vol) return { ok: false, code: 'disconnected', message: 'El volumen no está conectado' };
      return {
        ok: true,
        totalBytes: vol.totalBytes,
        freeBytes: vol.freeBytes,
        fileSystem: vol.fileSystem,
        ...(vol.maxFileBytes !== undefined ? { maxFileBytes: vol.maxFileBytes } : {}),
        latencyMs: 3,
      };
    }
    if (l.type === 's3') {
      if (l.secretKey === 'wrong') return { ok: false, code: 'AccessDenied', message: 's3 bucket: HTTP 403 SignatureDoesNotMatch' };
      if (l.bucket === 'no-such-bucket') return { ok: false, code: 'AccessDenied', message: `s3: the bucket ${l.bucket} does not exist` };
      return { ok: true, totalBytes: 0, freeBytes: 0, latencyMs: 64 };
    }
    if (l.type === 'webDav') {
      if (l.password === 'wrong') return { ok: false, code: 'AccessDenied', message: 'webdav propfind: HTTP 401' };
      return { ok: true, totalBytes: 1_000 * GB, freeBytes: 640 * GB, latencyMs: 41 };
    }
    if (l.type === 'remote') {
      if (l.access.kind === 'sftp') {
        if (l.access.auth.method === 'password' && l.access.auth.password === 'wrong') return { ok: false, code: 'AccessDenied', message: 'Credenciales rechazadas' };
        if (l.access.auth.method === 'privateKey' && !l.access.auth.keyPath.trim()) return { ok: false, code: 'AccessDenied', message: 'Falta la clave privada' };
      } else if (l.access.password === 'wrong') {
        return { ok: false, code: 'AccessDenied', message: 'Credenciales rechazadas' };
      }
      // TOFU: the first test presents the key; once confirmed it is sent back with the draft.
      const presented = mockHostKey(l.host);
      if (l.access.kind === 'sftp' && l.hostKey !== presented) {
        return { ok: false, code: l.hostKey ? 'hostKeyMismatch' : 'hostKeyUnknown', message: 'Huella sin confirmar', hostKey: presented };
      }
      return { ok: true, totalBytes: 2_000 * GB, freeBytes: 1_200 * GB, latencyMs: 38 };
    }
    return { ok: true, latencyMs: 1 };
  }

  move(id: string, root: string): { movedFiles: number; movedBytes: number } {
    const stored = this.items.get(id);
    if (!stored) throw new BackendError('not_found');
    stored.dto.location = { ...stored.dto.location, root };
    this.invalidate([['destinations'], ['destination', id]]);
    return { movedFiles: stored.dto.versions, movedBytes: stored.dto.usedByArka };
  }

  eject(id: string): EjectReportDto {
    const stored = this.items.get(id);
    if (!stored) throw new BackendError('not_found');
    const uuid = stored.dto.location.volumeUuid;
    if (!uuid) throw new BackendError('unavailable');
    this.unplug(uuid, Date.now());
    return { ejected: true, waitedWrites: true };
  }

  ejectVolume(target: { planId: string } | { volumeUuid: string }): EjectReportDto {
    const uuid = 'volumeUuid' in target ? target.volumeUuid : FOTOS_UUID;
    this.unplug(uuid, Date.now());
    return { ejected: true, waitedWrites: true };
  }

  /** A volume is unplugged: its destination goes «Sin conexión». */
  unplug(uuid: string, now: number): void {
    this.volumes = this.volumes.filter((v) => v.uuid !== uuid);
    for (const { dto } of this.items.values()) {
      if (dto.location.volumeUuid !== uuid) continue;
      dto.mounted = false;
      dto.status = 'disconnected';
      dto.statusSince = new Date(now).toISOString();
    }
    this.invalidate([['destinations'], ['schematic'], ['volumes']]);
  }

  /** A known volume is plugged in again: its destination comes back. */
  plug(uuid: string, now: number): void {
    const stored = [...this.items.values()].find((s) => s.dto.location.volumeUuid === uuid);
    if (!this.volumes.some((v) => v.uuid === uuid)) {
      this.volumes.push(this.volume(uuid, stored?.dto.name ?? uuid, 'removable', 'exfat', 64, 21, stored?.dto.id));
    }
    if (stored) {
      stored.dto.mounted = true;
      stored.dto.status = 'connected';
      stored.dto.statusSince = new Date(now).toISOString();
    }
    this.invalidate([['destinations'], ['schematic'], ['volumes']]);
  }

  /**
   * "Entregar ahora": the connected destinations with copies waiting deliver them, with
   * `destination://progress` for ~1.6 s.
   */
  deliver(id: string | undefined, versions: readonly VersionDto[], plans: readonly PlanDto[]): { pending: number; disconnected: number } {
    const list = this.list(versions, plans).filter((d) => (id === undefined || d.id === id) && d.pending > 0);
    const decorated = this.decorateVersions({ items: [...versions], total: versions.length, offset: 0 }, versions).items;
    let disconnected = 0;
    let pending = 0;
    for (const d of list) {
      pending += d.pending;
      if (!d.mounted) {
        disconnected += 1;
        continue;
      }
      const waiting = decorated.filter((v) => v.copies?.some((c) => c.destinationId === d.id && c.state === 'pending'));
      this.play(d.id, waiting);
    }
    return { pending, disconnected };
  }

  // --- Transfers (SDD §6.11.2) ---------------------------------------------------------

  /** The available copies of `from` within the scope (decorated like the Registro). */
  private copiesOf(fromId: string, planIds: string[] | undefined, versions: readonly VersionDto[]): VersionDto[] {
    const decorated = this.decorateVersions({ items: [...versions], total: versions.length, offset: 0 }, versions).items;
    return decorated.filter(
      (v) => v.status !== 'deleted' && (planIds === undefined || planIds.includes(v.planId)) && v.copies?.some((c) => c.destinationId === fromId && c.state === 'available'),
    );
  }

  previewTransfer(req: Omit<TransferRequest, 'retargetPlans' | 'removeSource'>, versions: readonly VersionDto[], plans: readonly PlanDto[]): TransferPreviewDto {
    const from = this.items.get(req.fromId)?.dto;
    const to = this.items.get(req.toId)?.dto;
    if (!from || !to) throw new BackendError('not_found');
    this.list(versions, plans);
    const candidates = this.copiesOf(from.id, req.planIds, versions);
    const present = candidates.filter((v) => v.copies?.some((c) => c.destinationId === to.id && c.state === 'available'));
    const fat32 = (to.fileSystem ?? '').toLowerCase() === 'fat32';
    const tooLarge = candidates.filter((v) => !present.includes(v) && fat32 && v.storedSize > FAT32_MAX);
    const toCopy = candidates.filter((v) => !present.includes(v) && !tooLarge.includes(v));
    const bytes = toCopy.reduce((s, v) => s + v.storedSize, 0);
    const quotaLeft = to.quota ? Math.max(0, to.quota.maxBytes - to.usedByArka) : undefined;
    const room = [to.freeBytes, quotaLeft].filter((x): x is number => x !== undefined);
    const remote = from.location.kind === 'remote' || to.location.kind === 'remote';
    const planChanges = plans
      .filter((p) => req.planIds === undefined || req.planIds.includes(p.id))
      .map((p) => {
        const targets = this.targets.get(p.id) ?? [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' as const }];
        const role = targets.find((t) => t.destinationId === from.id)?.role;
        const own = candidates.filter((v) => v.planId === p.id);
        if (!role && own.length === 0) return null;
        const hasTo = targets.some((t) => t.destinationId === to.id);
        return {
          planId: p.id,
          planName: p.name,
          serverName: p.serverName,
          role: role ?? 'none',
          change: !role ? 'keep' : !hasTo ? 'replace' : role === 'primary' ? 'promote' : 'merge',
          versions: own.length,
          bytes: own.reduce((s, v) => s + v.storedSize, 0),
        };
      })
      .filter((x): x is NonNullable<typeof x> => x !== null);
    return {
      fromId: from.id,
      fromName: from.name,
      fromConnected: from.mounted,
      toId: to.id,
      toName: to.name,
      toConnected: to.mounted,
      sameLocation: from.id === to.id,
      busy: this.transfers.some((t) => isOpen(t) && t.state !== 'failed' && [t.fromId, t.toId].some((x) => x === from.id || x === to.id)),
      versions: toCopy.length,
      bytes,
      alreadyPresent: present.length,
      alreadyPresentBytes: present.reduce((s, v) => s + v.storedSize, 0),
      tooLarge: tooLarge.map((v) => ({ versionId: v.id, planId: v.planId, planName: v.planName, createdAt: v.createdAt, bytes: v.storedSize })),
      ...(to.freeBytes !== undefined ? { freeBytes: to.freeBytes } : {}),
      ...(quotaLeft !== undefined ? { quotaLeftBytes: quotaLeft } : {}),
      fits: room.every((r) => bytes <= r),
      ...this.transferSpeed(from, to, bytes, remote),
      plans: planChanges,
      ...this.transferCrypto(from.id, to.id, candidates),
    };
  }

  /** The slower of the two measured speeds, or a rough one by kind (approximate). */
  private transferSpeed(from: DestinationDto, to: DestinationDto, bytes: number, remote: boolean): { estimatedSeconds: number; estimateApproximate: boolean } {
    const read = from.speed.readBps ?? from.speed.writeBps;
    const write = to.speed.writeBps;
    if (read && write) return { estimatedSeconds: Math.ceil(bytes / Math.min(read, write)), estimateApproximate: false };
    return { estimatedSeconds: Math.round(bytes / (remote ? 10e6 : 100e6)), estimateApproximate: true };
  }

  /** What the encryption asks of a transfer (SDD §6.11.2). */
  private transferCrypto(fromId: string, toId: string, candidates: VersionDto[]): { decrypts: boolean; reencrypts: boolean; needsUnlock: boolean } {
    const source = this.crypto.get(fromId);
    const target = this.crypto.get(toId);
    const sealed = source !== undefined && candidates.length > 0;
    const sameKey = source !== undefined && target !== undefined && source.keyId === target.keyId;
    const needsIdentity = sealed && !sameKey;
    return {
      decrypts: sealed && target === undefined,
      reencrypts: needsIdentity || (target !== undefined && source === undefined),
      needsUnlock: needsIdentity && !(source?.unlocked ?? false),
    };
  }

  transfer(req: TransferRequest, versions: readonly VersionDto[], plans: readonly PlanDto[]): string {
    const preview = this.previewTransfer(req, versions, plans);
    if (preview.decrypts && !req.allowDecrypt) throw new BackendError('decrypt_not_confirmed', 'errors.crypto.decryptNotConfirmed');
    if (preview.needsUnlock) throw new BackendError('destination_locked', 'errors.crypto.locked', req.fromId);
    if (preview.sameLocation) throw new BackendError('invalid_transfer', 'errors.validation.invalidTransfer');
    if (preview.busy) throw new BackendError('transfer_busy', 'errors.conflict.transferBusy');
    if (!preview.fromConnected || !preview.toConnected) throw new BackendError('unavailable');
    if (req.removeSource && req.mode !== 'move') throw new BackendError('invalid_transfer', 'errors.validation.invalidTransfer');
    const id = `transfer-${++this.seq}-${Date.now()}`;
    const dto: DestinationTransferDto = {
      id,
      fromId: preview.fromId,
      fromName: preview.fromName,
      toId: preview.toId,
      toName: preview.toName,
      mode: req.mode,
      ...(req.planIds ? { planIds: [...req.planIds] } : {}),
      retargetPlans: req.retargetPlans,
      removeSource: req.removeSource,
      state: 'copying',
      resumable: false,
      versionsTotal: preview.versions + preview.alreadyPresent + preview.tooLarge.length,
      copied: 0,
      alreadyPresent: preview.alreadyPresent,
      tooLarge: preview.tooLarge.length,
      failed: 0,
      released: 0,
      bytesTotal: preview.bytes,
      bytesDone: 0,
      createdAt: new Date().toISOString(),
    };
    this.transfers.unshift(dto);
    this.runTransfer(dto, req, versions);
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['activity'], ['dedupRepository', dto.fromId], ['dedupRepository', dto.toId]]);
    return id;
  }

  /** ~4 s of progress (two lines: source → Mac and Mac → new), then the effects. */
  private runTransfer(dto: DestinationTransferDto, req: TransferRequest, versions: readonly VersionDto[]): void {
    const candidates = this.copiesOf(dto.fromId, req.planIds, versions).filter(
      (v) => !v.copies?.some((c) => c.destinationId === dto.toId && c.state === 'available'),
    );
    const steps = 40;
    let step = 0;
    const timer = setInterval(() => {
      step += 1;
      const fraction = Math.min(1, step / steps);
      dto.bytesDone = Math.round(dto.bytesTotal * fraction);
      dto.copied = Math.min(candidates.length, Math.floor(candidates.length * fraction));
      const current = candidates[Math.min(candidates.length - 1, dto.copied)];
      if (step < steps) {
        const left = dto.bytesTotal - dto.bytesDone;
        this.transferProgress.emit([
          {
            transferId: dto.id,
            fromId: dto.fromId,
            toId: dto.toId,
            state: 'copying',
            versionsDone: dto.copied + dto.alreadyPresent,
            versionsTotal: dto.versionsTotal,
            bytesDone: dto.bytesDone,
            bytesTotal: dto.bytesTotal,
            throughputBps: 85_000_000,
            etaS: Math.round(left / 85_000_000),
            ...(current ? { current: `${current.createdAt.slice(0, 10)}.zip` } : {}),
          },
        ]);
        if (current) {
          const line = { versionId: current.id, planId: current.planId, bytesDone: dto.bytesDone, bytesTotal: dto.bytesTotal, remaining: candidates.length - dto.copied, throughputBps: 85_000_000 };
          this.progress.emit([
            { destinationId: dto.fromId, ...line },
            { destinationId: dto.toId, ...line },
          ]);
        }
        return;
      }
      clearInterval(timer);
      this.transferTimers.delete(dto.id);
      this.finishTransfer(dto, req, candidates);
    }, 100);
    this.transferTimers.set(dto.id, timer);
  }

  private finishTransfer(dto: DestinationTransferDto, req: TransferRequest, copied: VersionDto[]): void {
    const to = this.items.get(dto.toId);
    const from = this.items.get(dto.fromId);
    for (const v of copied) to?.delivered.add(v.id);
    if (req.retargetPlans) {
      for (const [planId, targets] of this.targets) {
        if (req.planIds && !req.planIds.includes(planId)) continue;
        const source = targets.find((t) => t.destinationId === dto.fromId);
        if (!source) continue;
        const existing = targets.find((t) => t.destinationId === dto.toId);
        const next = targets
          .filter((t) => t.destinationId !== dto.toId)
          .map((t) => (t.destinationId === dto.fromId ? (existing && source.role !== 'primary' ? existing : { ...source, destinationId: dto.toId }) : t));
        this.targets.set(planId, next.sort((a, b) => (a.role === 'primary' ? -1 : b.role === 'primary' ? 1 : 0)));
      }
      // A task without destinations of its own used Este Mac: it moves too.
      if (dto.fromId === THIS_MAC_DESTINATION) {
        for (const v of copied) {
          if (!this.targets.has(v.planId)) this.targets.set(v.planId, [{ destinationId: dto.toId, role: 'primary' }]);
        }
      }
    }
    if (dto.mode === 'move') {
      dto.released = copied.length;
      for (const v of copied) from?.delivered.delete(v.id);
    }
    if (req.removeSource && from && !from.dto.isDefault && ![...this.targets.values()].some((ts) => ts.some((t) => t.destinationId === dto.fromId))) {
      this.items.delete(dto.fromId);
    }
    dto.state = 'succeeded';
    dto.bytesDone = dto.bytesTotal;
    dto.finishedAt = new Date().toISOString();
    if (to) to.dto.lastDeliveryAt = dto.finishedAt;
    this.transferProgress.emit([]);
    this.progress.emit([]);
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['versions'], ['plans'], ['destination', dto.toId], ['destination', dto.fromId], ['activity'], ['dedupRepository', dto.fromId], ['dedupRepository', dto.toId]]);
  }

  cancelTransfer(id: string): void {
    const dto = this.transfers.find((t) => t.id === id);
    if (!dto) throw new BackendError('not_found');
    if (!isOpen(dto)) throw new BackendError('invalid_input');
    const timer = this.transferTimers.get(id);
    if (timer) clearInterval(timer);
    this.transferTimers.delete(id);
    dto.state = 'cancelled';
    dto.resumable = false;
    dto.finishedAt = new Date().toISOString();
    this.transferProgress.emit([]);
    this.progress.emit([]);
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['activity'], ['dedupRepository', dto.fromId], ['dedupRepository', dto.toId]]);
  }

  resumeTransfer(id: string, versions: readonly VersionDto[]): void {
    const dto = this.transfers.find((t) => t.id === id);
    if (!dto) throw new BackendError('not_found');
    if (dto.state !== 'failed' || !dto.resumable) throw new BackendError('invalid_input');
    dto.state = 'copying';
    dto.resumable = false;
    delete dto.reason;
    delete dto.finishedAt;
    this.runTransfer(
      dto,
      { fromId: dto.fromId, toId: dto.toId, mode: dto.mode, ...(dto.planIds ? { planIds: dto.planIds } : {}), retargetPlans: dto.retargetPlans, removeSource: dto.removeSource },
      versions,
    );
    this.invalidate([['destinations'], ['transfers']]);
  }

  getTransfer(id: string): DestinationTransferDto {
    const dto = this.transfers.find((t) => t.id === id);
    if (!dto) throw new BackendError('not_found');
    return structuredClone(dto);
  }

  listTransfers(openOnly: boolean): DestinationTransferDto[] {
    return structuredClone(this.transfers.filter((t) => !openOnly || isOpen(t)).slice(0, 20));
  }

  // --- Maximum space (SDD §6.11.3) -------------------------------------------------------

  setQuota(id: string, quota: DestinationQuotaDto | undefined): void {
    const stored = this.items.get(id);
    if (!stored) throw new BackendError('not_found');
    if (quota && (quota.maxBytes < 1e9 || quota.warnAtPercent < 1 || quota.warnAtPercent > 100)) throw new BackendError('invalid_input');
    if (quota) stored.dto.quota = { ...quota };
    else {
      delete stored.dto.quota;
      stored.dto.spaceLevel = 'ok';
    }
    this.invalidate([['destinations'], ['destination', id], ['schematic'], ['activity']]);
  }

  previewQuota(id: string, quota: DestinationQuotaDto, versions: readonly VersionDto[], plans: readonly PlanDto[]): QuotaPreviewDto {
    const d = this.list(versions, plans).find((x) => x.id === id);
    if (!d) throw new BackendError('not_found');
    const here = this.copiesOf(id, undefined, versions).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
    const used = here.reduce((s, v) => s + v.storedSize, 0);
    const byPlan = new Map<string, VersionDto[]>();
    for (const v of here) byPlan.set(v.planId, [...(byPlan.get(v.planId) ?? []), v]);
    const wouldFree: VersionDto[] = [];
    let after = used;
    if (quota.whenFull === 'freeOldest') {
      const left = new Map([...byPlan].map(([p, vs]) => [p, vs.length]));
      for (const v of here) {
        if (after <= quota.maxBytes) break;
        const own = byPlan.get(v.planId) ?? [];
        const newest = own[own.length - 1];
        if (newest?.id === v.id || (left.get(v.planId) ?? 0) <= 1 || v.pinned) continue;
        wouldFree.push(v);
        after -= v.storedSize;
        left.set(v.planId, (left.get(v.planId) ?? 1) - 1);
      }
    }
    const planDtos = [...byPlan].map(([planId, vs]) => {
      const average = Math.round(vs.reduce((s, v) => s + v.storedSize, 0) / vs.length);
      const next = Math.round(average * 1.2);
      const nextFits = quota.whenFull === 'stopAndWarn' ? used + next <= quota.maxBytes : next <= quota.maxBytes;
      return { planId, planName: vs[0]?.planName ?? '', averageBytes: average, fitsVersions: Math.floor(quota.maxBytes / Math.max(1, average)), nextFits };
    });
    return {
      usedBytes: used,
      maxBytes: quota.maxBytes,
      ...(d.totalBytes !== undefined ? { totalBytes: d.totalBytes } : {}),
      ...(d.freeBytes !== undefined ? { freeBytes: d.freeBytes } : {}),
      wouldFree: wouldFree.map((v) => ({ versionId: v.id, planId: v.planId, planName: v.planName, createdAt: v.createdAt, bytes: v.storedSize })),
      freedBytes: used - after,
      exceededAfter: after > quota.maxBytes,
      blockedPlans: planDtos.filter((p) => !p.nextFits),
      plans: planDtos,
    };
  }

  // --- Encryption (SDD §16.1) -----------------------------------------------------------------

  prepareEncryption(): RecoveryKeyDto {
    return { words: [...MOCK_RECOVERY_WORDS], minPasswordChars: 12, minPasswordStrength: 3 };
  }

  private cryptoOf(id: string): MockCrypto {
    const c = this.crypto.get(id);
    if (!c) throw new BackendError('encryption_state', 'errors.validation.encryptionState');
    return c;
  }

  private connected(id: string): DestinationDto {
    const d = this.items.get(id)?.dto;
    if (!d) throw new BackendError('not_found');
    if (!d.mounted) throw new BackendError('unavailable');
    return d;
  }

  /** Keys the destination already holds from an earlier activation (their password). */
  private readonly leftKeys = new Map<string, { password: string; previous: number }>();

  enableEncryption(id: string, password: string, recoveryKey: string, remember: boolean, previousPassword?: string): void {
    const d = this.connected(id);
    if (this.crypto.has(id)) throw new BackendError('encryption_state', 'errors.validation.encryptionState');
    if (weak(password)) throw new BackendError('weak_password', 'errors.validation.weakPassword');
    if (normalizeWords(recoveryKey).split(' ').length !== 24) throw new BackendError('invalid_recovery_key', 'errors.crypto.invalidRecoveryKey');
    const left = this.leftKeys.get(id);
    if (left && (previousPassword ?? password) !== left.password) throw new BackendError('wrong_password', 'errors.crypto.wrongPassword');
    this.crypto.set(id, {
      password,
      recovery: normalizeWords(recoveryKey),
      keyId: keyIdOf(`${id}:${++this.seq}`),
      previous: left ? left.previous + 1 : 0,
      enabledAt: new Date().toISOString(),
      unlocked: true,
      remembered: remember,
    });
    this.leftKeys.delete(id);
    d.encrypted = true;
    this.invalidate([['destinations'], ['destination', id], ['schematic'], ['activity'], ['dedupRepository', id]]);
  }

  private opens(c: MockCrypto, credential: Credential): boolean {
    return 'password' in credential ? credential.password === c.password : normalizeWords(credential.recoveryKey) === c.recovery;
  }

  private refuse(credential: Credential): never {
    if ('recoveryKey' in credential) throw new BackendError('invalid_recovery_key', 'errors.crypto.invalidRecoveryKey');
    throw new BackendError('wrong_password', 'errors.crypto.wrongPassword');
  }

  changePassword(id: string, current: Credential, newPassword: string, remember: boolean): void {
    this.connected(id);
    const c = this.cryptoOf(id);
    if (weak(newPassword)) throw new BackendError('weak_password', 'errors.validation.weakPassword');
    if (!this.opens(c, current)) this.refuse(current);
    c.password = newPassword;
    c.unlocked = true;
    c.remembered = remember;
    this.invalidate([['destinations'], ['destination', id], ['activity'], ['dedupRepository', id]]);
  }

  rotateKey(id: string, password: string, recoveryKey: string): void {
    this.connected(id);
    const c = this.cryptoOf(id);
    if (password !== c.password) throw new BackendError('wrong_password', 'errors.crypto.wrongPassword');
    if (normalizeWords(recoveryKey).split(' ').length !== 24) throw new BackendError('invalid_recovery_key', 'errors.crypto.invalidRecoveryKey');
    c.keyId = keyIdOf(`${id}:${++this.seq}:rotated`);
    c.previous += 1;
    c.recovery = normalizeWords(recoveryKey);
    c.unlocked = true;
    this.invalidate([['destinations'], ['destination', id], ['schematic'], ['activity'], ['dedupRepository', id]]);
  }

  disableEncryption(id: string): void {
    const c = this.cryptoOf(id);
    // The keys stay in the destination (they open the older copies).
    this.leftKeys.set(id, { password: c.password, previous: c.previous });
    this.crypto.delete(id);
    this.invalidate([['destinations'], ['destination', id], ['schematic'], ['activity'], ['dedupRepository', id]]);
  }

  unlock(id: string, credential: Credential, remember: boolean): void {
    this.connected(id);
    const c = this.cryptoOf(id);
    if (!this.opens(c, credential)) this.refuse(credential);
    c.unlocked = true;
    if ('password' in credential) c.remembered = remember;
    this.invalidate([['destinations'], ['destination', id]]);
  }

  lock(id: string): void {
    const c = this.crypto.get(id);
    if (c) {
      c.unlocked = false;
      c.remembered = false;
    }
    this.invalidate([['destinations'], ['destination', id]]);
  }

  /**
   * A version can be read now: an available copy in clear, or an encrypted one whose
   * destination is unlocked (or remembers its password). Otherwise `destination_locked`.
   */
  ensureReadable(versionIds: readonly string[], versions: readonly VersionDto[]): void {
    const decorated = this.decorateVersions({ items: versions.filter((v) => versionIds.includes(v.id)), total: 0, offset: 0 }, versions).items;
    for (const v of decorated) {
      const available = (v.copies ?? []).filter((c) => c.state === 'available');
      if (available.length === 0 || available.some((c) => !c.encrypted)) continue;
      if (available.some((c) => this.crypto.get(c.destinationId)?.unlocked || this.crypto.get(c.destinationId)?.remembered)) continue;
      const first = available[0];
      throw new BackendError('destination_locked', 'errors.crypto.locked', first?.destinationId ?? '');
    }
  }

  /** Mock seam: the copy of `versionId` in Este Mac is gone; the encrypted pen drive keeps it. */
  loseFromThisMac(versionId: string): void {
    this.macMissing.add(versionId);
    this.invalidate([['versions'], ['destinations'], ['schematic']]);
  }

  /** `RepairVersion`: the copy lost in Este Mac comes back from the pen drive. */
  repairFromCopy(versionId: string): boolean {
    if (!this.macMissing.delete(versionId)) return false;
    this.invalidate([['versions'], ['destinations'], ['schematic'], ['plan']]);
    return true;
  }

  // --- Speed (SDD §6.11.1) ---------------------------------------------------------------------

  advice(planId: string | undefined, sizeBytes: number | undefined, versions: readonly VersionDto[], plans: readonly PlanDto[]): DestinationAdviceDto {
    const list = this.list(versions, plans).filter((d) => d.enabled);
    const last = planId ? versions.filter((v) => v.planId === planId && v.status !== 'deleted').sort((a, b) => b.createdAt.localeCompare(a.createdAt))[0] : undefined;
    const next = last?.storedSize ?? sizeBytes;
    const size = next ?? 0;
    const assumed = (d: DestinationDto) => (d.kind === 'sftp' || d.kind === 'ftp' || d.kind === 's3Compatible' || d.kind === 'webDav' ? 10e6 : d.kind === 'usbStick' ? 30e6 : d.kind === 'networkShare' ? 50e6 : d.kind === 'externalDisk' ? 100e6 : 300e6);
    const scored = list.map((d) => {
      const availability = d.speed.availabilityPermille !== undefined ? d.speed.availabilityPermille / 1000 : d.mounted ? 0.8 : 0.5;
      const speed = d.speed.writeBps ? Math.min(1, Math.max(0, Math.log10(Math.max(1, d.speed.writeBps / 1e6)) / 3)) : 0.5;
      const room = d.quota ? Math.min(d.freeBytes ?? Infinity, d.quota.maxBytes - d.usedByArka) : d.freeBytes;
      const space = room === undefined ? 0.5 : room < Math.max(1, size) ? 0 : Math.min(1, Math.max(0.1, room / Math.max(1, size) / 10));
      const score = Math.round(availability * 50 + speed * 30 + space * 20);
      const rate = d.speed.writeBps ?? assumed(d);
      const pendingBytes = d.pending * size;
      return {
        d,
        estimate: {
          destinationId: d.id,
          score,
          ...(next !== undefined ? { copySeconds: Math.ceil(size / rate) } : {}),
          approximate: d.speed.writeBps === undefined,
          ...(pendingBytes > 0 ? { pendingSeconds: Math.ceil(pendingBytes / rate) } : {}),
          slowPrimary: d.speed.tier === 'turtle',
          unreliablePrimary: d.speed.availabilityPermille !== undefined && d.speed.availabilityPermille < 900,
        },
      };
    });
    const best = (filter: (d: DestinationDto) => boolean, except?: string) =>
      scored
        .filter((x) => filter(x.d) && x.d.id !== except)
        .sort((a, b) => b.estimate.score - a.estimate.score)[0]?.d.id;
    const primary = best((d) => d.mounted);
    const offsite = best((d) => d.kind === 'sftp' || d.kind === 'ftp' || d.kind === 's3Compatible' || d.kind === 'webDav' || d.kind === 'networkShare', primary);
    return {
      ...(next !== undefined ? { nextCopyBytes: next } : {}),
      ...(primary ? { recommendedPrimary: primary } : {}),
      ...(offsite ? { recommendedOffsite: offsite } : {}),
      destinations: scored.map((x) => x.estimate),
    };
  }

  // --- Recovery from the copies (SDD §16.2) -------------------------------------------------

  /** Mock seam (`?recovery=1`): the KINGSTON pen drive is plugged in (an empty Arka too). */
  plugRecoveryVolume(): void {
    if (!this.volumes.some((v) => v.uuid === UNKNOWN_UUID)) this.volumes.push(this.volume(UNKNOWN_UUID, 'KINGSTON', 'removable', 'fat32', 32, 30));
  }

  /** The KINGSTON pen drive holds an encrypted Arka repository; the known destinations too. */
  recoverySources(): RecoverySourceDto[] {
    const out: RecoverySourceDto[] = [];
    const kingston = this.volumes.find((v) => v.uuid === UNKNOWN_UUID);
    if (kingston) {
      out.push({
        key: `volume:${UNKNOWN_UUID}:${RECOVERY_ROOT}`,
        ...(kingston.destinationId ? { destinationId: kingston.destinationId } : {}),
        volumeUuid: UNKNOWN_UUID,
        root: RECOVERY_ROOT,
        name: kingston.name,
        path: `${kingston.mountPoint}/${RECOVERY_ROOT}`,
        kind: 'usbStick',
        encrypted: true,
        hasConfig: true,
        connected: true,
      });
    }
    for (const { dto } of this.items.values()) {
      if (dto.location.kind === 'volume' && dto.kind !== 'thisMac') continue;
      if (out.some((s) => s.destinationId === dto.id)) continue;
      out.push({
        key: `destination:${dto.id}`,
        destinationId: dto.id,
        name: dto.name,
        path: dto.location.kind === 'remote' ? `${dto.location.access ?? 'sftp'}://${dto.location.host ?? ''}${dto.location.root}` : '~/ArkaBackups',
        kind: dto.kind,
        encrypted: this.crypto.has(dto.id),
        hasConfig: false,
        connected: dto.mounted,
      });
    }
    return out;
  }

  openRecovery(source: RecoverySourceInput, credential: Credential | undefined, remember: boolean): string {
    let id: string;
    if ('destinationId' in source) {
      this.connected(source.destinationId);
      id = source.destinationId;
    } else {
      const known = [...this.items.values()].find((s) => s.dto.location.volumeUuid === source.volumeUuid && s.dto.location.root === source.root);
      if (known) id = known.dto.id;
      else {
        const vol = this.volumes.find((v) => v.uuid === source.volumeUuid);
        if (!vol) throw new BackendError('unavailable');
        id = this.add(vol.name, { kind: source.kind ?? 'usbStick', location: { type: 'volume', volumeUuid: source.volumeUuid, root: source.root } }, Date.now());
        if (source.volumeUuid === UNKNOWN_UUID) {
          // Its keys come from the previous Arka: the same password and recovery key.
          this.leftKeys.set(id, { password: MOCK_ENCRYPTION_PASSWORD, previous: 0 });
        }
      }
    }
    const left = this.leftKeys.get(id);
    if (left && !this.crypto.has(id)) {
      // Encrypted in the previous Arka: it keeps encrypting with the same keys.
      this.crypto.set(id, {
        password: left.password,
        recovery: MOCK_RECOVERY_WORDS.join(' '),
        keyId: keyIdOf(`${id}:recovered`),
        previous: left.previous,
        enabledAt: new Date().toISOString(),
        unlocked: false,
        remembered: false,
      });
      this.leftKeys.delete(id);
    }
    const c = this.crypto.get(id);
    if (c) {
      if (!credential && !c.unlocked && !c.remembered) throw new BackendError('destination_locked', 'errors.crypto.locked', id);
      if (credential) {
        if (!this.opens(c, credential)) this.refuse(credential);
        c.unlocked = true;
        if ('password' in credential) c.remembered = remember;
      }
    }
    this.invalidate([['destinations'], ['schematic']]);
    return id;
  }

  recoverySnapshot(id: string): RecoverySnapshotDto {
    this.connected(id);
    const c = this.crypto.get(id);
    if (c && !c.unlocked && !c.remembered) throw new BackendError('destination_locked', 'errors.crypto.locked', id);
    const fromKingston = this.items.get(id)?.dto.location.volumeUuid === UNKNOWN_UUID;
    if (!fromKingston) return { destinationId: id, encrypted: c !== undefined, versions: 0, unauthenticated: false };
    this.recoveryPending = true;
    return {
      destinationId: id,
      encrypted: true,
      xml: this.snapshotXml(),
      secretsPassword: MOCK_SNAPSHOT_SECRET,
      versions: this.snapshotVersions,
      lastCopyAt: new Date(this.startedAt - 5 * HOUR).toISOString(),
      unauthenticated: false,
    };
  }

  private play(destinationId: string, versions: VersionDto[]): void {
    const stored = this.items.get(destinationId);
    if (!stored || versions.length === 0) return;
    const steps = 16;
    let step = 0;
    const timer = setInterval(() => {
      step += 1;
      const v = versions[0];
      if (!v) return;
      if (step < steps) {
        this.progress.emit([
          {
            destinationId,
            versionId: v.id,
            planId: v.planId,
            bytesDone: Math.round((v.storedSize * step) / steps),
            bytesTotal: v.storedSize,
            remaining: versions.length,
            throughputBps: 48_000_000,
          },
        ]);
        return;
      }
      clearInterval(timer);
      for (const x of versions) stored.delivered.add(x.id);
      stored.dto.lastDeliveryAt = new Date().toISOString();
      this.progress.emit([]);
      this.invalidate([['destinations'], ['schematic'], ['versions'], ['destination', destinationId], ['activity'], ['dedupRepository', destinationId]]);
    }, 100);
  }
}

/** A stable fake SSH fingerprint per host. */
export function mockHostKey(host: string): string {
  let h = 2166136261;
  for (const c of host) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0;
  const bytes = Array.from({ length: 32 }, (_, i) => String.fromCharCode(65 + ((h >>> (i % 24)) + i * 7) % 26)).join('');
  return `SHA256:${bytes}${host.length.toString(36)}Q`;
}

/** Queued, running or paused by a failure that "Reanudar" continues. */
function isOpen(t: Pick<DestinationTransferDto, 'state' | 'resumable'>): boolean {
  return t.state === 'queued' || t.state === 'copying' || t.state === 'retargeting' || t.state === 'cleaning' || (t.state === 'failed' && t.resumable);
}

/** The password of the secrets of the recovery snapshot (random in the backend). */
export const MOCK_SNAPSHOT_SECRET = 'instantanea-aleatoria-1';

/** The tier of a sustained write speed (domain `SpeedTier::from_write_mbps`). */
export function tierOf(writeBps: number): NonNullable<DestinationSpeedDto['tier']> {
  const mbps = writeBps / 1_000_000;
  if (mbps < 5) return 'turtle';
  if (mbps < 25) return 'slow';
  if (mbps < 100) return 'normal';
  if (mbps <= 400) return 'fast';
  return 'lightning';
}

/** A stable 16-hex key id. */
function keyIdOf(seed: string): string {
  let h = 2166136261;
  for (const c of seed) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0;
  let out = '';
  for (let i = 0; i < 16; i++) out += ((h >>> ((i * 4) % 28)) & 0xf).toString(16);
  return out;
}
