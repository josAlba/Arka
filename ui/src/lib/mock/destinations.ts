/**
 * The destinations in the browser (2B-dest, SDD §6.11, §10.6): Este Mac, a pen drive with a
 * copy waiting, a NAS reached by SFTP that is not answering and an unknown pen drive mounted
 * right now. It decorates the read models of the engine (schematic, tasks, Registro) with the
 * destinations of each task and the copies of each version, and plays the deliveries of the
 * synchronizer (`destination://progress`).
 */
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

  constructor(
    private readonly invalidate: (keys: string[][]) => void,
    now: number,
    seeded: boolean,
  ) {
    const mac = base(THIS_MAC_DESTINATION, 'Este Mac', 'thisMac', { kind: 'thisMac', root: '', plainFtp: false }, now);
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
    const usb = base(USB_ID, 'Pendrive azul', 'usbStick', { kind: 'volume', volumeUuid: USB_UUID, root: 'Arka', plainFtp: false }, now);
    usb.totalBytes = 64 * GB;
    usb.freeBytes = 21 * GB;
    usb.fileSystem = 'exfat';
    usb.lastDeliveryAt = new Date(now - 26 * HOUR).toISOString();
    this.items.set(usb.id, { dto: usb, pending: new Set(), delivered: new Set() });
    const nas = base(
      NAS_ID,
      'NAS oficina',
      'sftp',
      { kind: 'remote', root: '/volume1/arka', host: 'nas.oficina.lan', port: 22, user: 'arka', access: 'sftp', plainFtp: false },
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
    if (role === 'primary') return version.status;
    if (destinationId === NAS_ID) return newest ? 'pending' : 'available';
    if (destinationId === USB_ID && newest && !stored?.delivered.has(version.id)) return 'pending';
    return 'available';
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
        encrypted: false,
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
        return { kind: 'thisMac', root: '', plainFtp: false };
      case 'volume':
        return { kind: 'volume', volumeUuid: l.volumeUuid, root: l.root, ...(l.share ? { share: l.share } : {}), plainFtp: false };
      case 'remote':
        return {
          kind: 'remote',
          root: l.root,
          host: l.host,
          port: l.access.port ?? (l.access.kind === 'sftp' ? 22 : 21),
          user: l.access.user,
          access: l.access.kind,
          plainFtp: l.access.kind === 'ftp' && (l.access.security ?? 'plain') === 'plain',
        };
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

  test(target: { destinationId: string } | { draft: DestinationDraft }): DestinationTestDto {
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
    if (l.type === 'remote') {
      if (l.access.password === 'wrong') return { ok: false, code: 'AccessDenied', message: 'Credenciales rechazadas' };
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
      estimatedSeconds: Math.round(bytes / (remote ? 10e6 : 100e6)),
      estimateApproximate: true,
      plans: planChanges,
      decrypts: false,
    };
  }

  transfer(req: TransferRequest, versions: readonly VersionDto[], plans: readonly PlanDto[]): string {
    const preview = this.previewTransfer(req, versions, plans);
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
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['activity']]);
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
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['versions'], ['plans'], ['destination', dto.toId], ['destination', dto.fromId], ['activity']]);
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
    this.invalidate([['destinations'], ['transfers'], ['schematic'], ['activity']]);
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
      this.invalidate([['destinations'], ['schematic'], ['versions'], ['destination', destinationId], ['activity']]);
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
