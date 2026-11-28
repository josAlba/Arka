/**
 * Ways into the server file explorer (SDD §14.12): the server panel of the schematic, the
 * panel of a files resource (its root), the Servers cards, the Git view and ⌘K.
 */
import type { AccessKind } from '@/lib/contracts';
import type { FileAccessKind } from '@/lib/contracts-files';
import { useFilesUi } from './store';

/** The accesses the explorer can browse, in order of preference. */
export const FILE_ACCESSES: readonly FileAccessKind[] = ['sftp', 'ftp', 'local'];

/** The access the explorer uses by default (`null`: the server has none, the button is off). */
export function explorerAccess(accesses: readonly AccessKind[]): FileAccessKind | null {
  return FILE_ACCESSES.find((a) => accesses.includes(a)) ?? null;
}

/** Opens the explorer on a server (optionally in a folder and with an access). */
export function exploreFiles(serverId: string, path?: string, access?: FileAccessKind): void {
  useFilesUi.getState().open({ serverId, ...(path ? { path } : {}), ...(access ? { access } : {}) });
}
