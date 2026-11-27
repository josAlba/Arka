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
  };
}

export class MockDestinations {
  readonly progress = new Emitter<DeliveryProgressDto[]>();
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
    if (role === 'primary') return version.status;
    const stored = this.items.get(destinationId);
    if (stored?.delivered.has(version.id)) return 'available';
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
      d.lineState = !d.enabled
        ? 'disabled'
        : !d.mounted
          ? 'offline'
          : d.failed > 0 || d.status === 'unavailable'
            ? 'error'
            : d.spaceLevel === 'low'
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
