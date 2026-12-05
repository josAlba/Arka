/**
 * Pure selection of the volume fields the schematic graph uses. `freeBytes` changes on every
 * poll, so it stays out of the graph identity: the ghost node reads it live from its own hook.
 */
import type { SchematicVolume, VolumeDto } from './contracts-destinations';

export function selectSchematicVolumes(volumes: readonly VolumeDto[] | undefined): SchematicVolume[] {
  return (volumes ?? []).map((v) => ({
    uuid: v.uuid,
    name: v.name,
    mountPoint: v.mountPoint,
    kind: v.kind,
    suggestedKind: v.suggestedKind,
    fileSystem: v.fileSystem,
    totalBytes: v.totalBytes,
    readOnly: v.readOnly,
    isSystem: v.isSystem,
    ...(v.destinationId !== undefined ? { destinationId: v.destinationId } : {}),
  }));
}

/** Identity of the graph: only these changes rebuild the schematic (free space does not). */
export function schematicVolumeKey(volumes: readonly SchematicVolume[]): string {
  return volumes
    .map((v) =>
      [v.uuid, v.name, v.mountPoint, v.kind, v.suggestedKind, v.fileSystem, v.totalBytes, v.readOnly, v.isSystem, v.destinationId ?? ''].join('\u0000'),
    )
    .join('\u0000');
}
