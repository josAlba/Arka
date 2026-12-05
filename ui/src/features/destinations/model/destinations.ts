/**
 * Pure helpers of the destinations (SDD §6.11): the groups of the Destinos screen, the tone of
 * a state, the targets of a task (exactly one primary) and whether a copy leaves this Mac.
 */
import type { HostKeyDto, PlanTargetDto } from '@/lib/contracts';
import {
  THIS_MAC_DESTINATION,
  type DestinationDto,
  type DestinationGroupDto,
  type DestinationKindDto,
  type DestinationTestDto,
  type SchematicVolume,
  type VolumeDto,
} from '@/lib/contracts-destinations';
import type { Tone } from '@/design-system/tone';

export const GROUP_ORDER: readonly DestinationGroupDto[] = ['thisMac', 'drives', 'network', 'cloud'];

/** The cards of the Destinos screen, by group (every group present, maybe empty). */
export function groupDestinations(list: readonly DestinationDto[]): { group: DestinationGroupDto; items: DestinationDto[] }[] {
  return GROUP_ORDER.map((group) => ({ group, items: list.filter((d) => d.group === group) }));
}

/** The tone of the state of a destination (icon + text always go with it). */
export function statusTone(d: Pick<DestinationDto, 'status' | 'failed' | 'mounted' | 'enabled'>): Tone {
  if (!d.enabled) return 'neutral';
  if (d.status === 'unavailable' || d.failed > 0) return 'err';
  if (!d.mounted || d.status === 'disconnected') return 'warn';
  return 'ok';
}

/** The schematic draws a fourth column only when there is a destination besides Este Mac. */
export function hasFourthColumn(list: readonly DestinationDto[] | undefined): boolean {
  return (list ?? []).some((d) => !d.isDefault);
}

/** Volumes mounted now that no destination uses (the ghost node "¿Usar X como destino?"). */
export function unknownVolumes(volumes: readonly SchematicVolume[] | undefined): SchematicVolume[] {
  return (volumes ?? []).filter((v) => !v.isSystem && !v.readOnly && v.destinationId === undefined);
}

export const DEFAULT_TARGETS: readonly PlanTargetDto[] = [{ destinationId: THIS_MAC_DESTINATION, role: 'primary' }];

/** The targets of a task with `id` as primary (the old primary leaves; a copy of `id` too). */
export function withPrimary(targets: readonly PlanTargetDto[], id: string): PlanTargetDto[] {
  const copies = targets.filter((t) => t.role === 'copy' && t.destinationId !== id);
  const old = targets.find((t) => t.role === 'primary');
  return [{ destinationId: id, role: 'primary', ...(old?.destinationId === id && old.retention ? { retention: old.retention } : {}) }, ...copies];
}

/** Adds or removes `id` as a copy (never the primary). */
export function toggleCopy(targets: readonly PlanTargetDto[], id: string, on: boolean): PlanTargetDto[] {
  if (targets.some((t) => t.role === 'primary' && t.destinationId === id)) return [...targets];
  const rest = targets.filter((t) => t.destinationId !== id);
  return on ? [...rest, { destinationId: id, role: 'copy' }] : rest;
}

/** Problems of a set of targets (mirrors the domain: exactly one primary, no repetitions). */
export function targetIssues(targets: readonly PlanTargetDto[]): ('noPrimary' | 'duplicate')[] {
  const out: ('noPrimary' | 'duplicate')[] = [];
  if (targets.filter((t) => t.role === 'primary').length !== 1) out.push('noPrimary');
  if (new Set(targets.map((t) => t.destinationId)).size !== targets.length) out.push('duplicate');
  return out;
}

/** Every copy stays on this Mac (no target is another kind): the wizard warns. */
export function onlyThisMac(targets: readonly PlanTargetDto[], destinations: readonly Pick<DestinationDto, 'id' | 'kind'>[]): boolean {
  return targets.every((t) => {
    const kind = destinations.find((d) => d.id === t.destinationId)?.kind ?? 'thisMac';
    return kind === 'thisMac';
  });
}

/** The kind a detected volume suggests. */
export function suggestedKind(v: Pick<VolumeDto, 'suggestedKind'>): DestinationKindDto {
  return v.suggestedKind;
}

/** Used / free fractions of the space ring (Arka, others, free), 0..1. */
export function spaceFractions(d: Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka'>): { arka: number; others: number; free: number } | null {
  const total = d.totalBytes ?? 0;
  if (!total || d.freeBytes === undefined) return null;
  const free = Math.min(1, Math.max(0, d.freeBytes / total));
  const arka = Math.min(1 - free, Math.max(0, d.usedByArka / total));
  return { arka, others: Math.max(0, 1 - free - arka), free };
}

/** "Este Mac", "Este Mac + 2 copias" from the names known. */
export function targetsSummary(targets: readonly PlanTargetDto[], destinations: readonly Pick<DestinationDto, 'id' | 'name'>[]): { primary: string; copies: number } {
  const primary = targets.find((t) => t.role === 'primary');
  return {
    primary: destinations.find((d) => d.id === primary?.destinationId)?.name ?? '—',
    copies: targets.filter((t) => t.role === 'copy').length,
  };
}

/**
 * The host key (or FTPS certificate) a test presented and that is not trusted yet (TOFU, like
 * servers): the UI shows it and asks to confirm it.
 */
export function presentedHostKey(
  test: Pick<DestinationTestDto, 'ok' | 'code' | 'hostKey'>,
  access: 'sftp' | 'ftp' | undefined,
): HostKeyDto | null {
  if (test.ok || !test.hostKey) return null;
  const changed = test.code === 'hostKeyMismatch' || test.code === 'hostKeyChanged';
  return { subject: access === 'ftp' ? 'certificate' : 'ssh', fingerprint: test.hostKey, trusted: false, changed };
}
