/**
 * Ways into the data explorer (SDD §14.13): a database version of the Registro (row and
 * report), the timeline of the resource panel, the step "Cuándo" of the restore and ⌘K.
 */
import type { VersionDto } from '@/lib/contracts';
import { useExplorerUi } from './store';

export type ExploreBlock = 'notDatabase' | 'unavailable';

/** Why a version cannot be explored (`null`: it can). The engine is checked by the dialog. */
export function exploreBlock(version: Pick<VersionDto, 'kind' | 'status'>): ExploreBlock | null {
  if (version.kind !== 'database') return 'notDatabase';
  if (version.status !== 'available') return 'unavailable';
  return null;
}

/** Opens the dialog before exploring a version. */
export function exploreVersion(versionId: string): void {
  useExplorerUi.getState().openPrepare(versionId);
}
