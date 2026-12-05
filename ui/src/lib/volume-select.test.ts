import { describe, expect, it } from 'vitest';
import type { VolumeDto } from './contracts-destinations';
import { schematicVolumeKey, selectSchematicVolumes } from './volume-select';

const volume = (over: Partial<VolumeDto> = {}): VolumeDto => ({
  uuid: 'UUID-1',
  name: 'KINGSTON',
  mountPoint: '/Volumes/KINGSTON',
  kind: 'removable',
  suggestedKind: 'thisMac',
  fileSystem: 'exfat',
  totalBytes: 64_000,
  freeBytes: 32_000,
  readOnly: false,
  isSystem: false,
  ...over,
});

describe('schematic volume selection', () => {
  it('keeps the graph identity stable while only free space changes', () => {
    const before = selectSchematicVolumes([volume({ freeBytes: 32_000 })]);
    const after = selectSchematicVolumes([volume({ freeBytes: 31_000 })]);
    expect(schematicVolumeKey(before)).toBe(schematicVolumeKey(after));
    expect('freeBytes' in (before[0] ?? {})).toBe(false);
  });

  it('changes the identity when a mount, its kind or its destination changes', () => {
    const base = selectSchematicVolumes([volume()]);
    expect(schematicVolumeKey(selectSchematicVolumes([volume({ mountPoint: '/Volumes/OTHER' })]))).not.toBe(schematicVolumeKey(base));
    expect(schematicVolumeKey(selectSchematicVolumes([volume({ kind: 'external' })]))).not.toBe(schematicVolumeKey(base));
    expect(schematicVolumeKey(selectSchematicVolumes([volume({ destinationId: 'd-1' })]))).not.toBe(schematicVolumeKey(base));
  });
});
