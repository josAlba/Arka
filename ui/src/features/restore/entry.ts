/**
 * Ways into the restore wizard (SDD §14.9): the navigation, the panel of a resource
 * ("Restaurar…"), a server ("Restaurar servidor a un momento…"), a version of the registry
 * (steps 1 and 2 already done) and ⌘K. Each opens the Restore screen with a preset.
 */
import type { VersionDto } from '@/lib/contracts';
import { useRestoreUi } from './store';

export function restoreResource(serverId: string, planId: string): void {
  useRestoreUi.getState().open({ serverId, planIds: [planId] });
}

/** Every resource of the server at one moment. */
export function restoreServer(serverId: string): void {
  useRestoreUi.getState().open({ serverId });
}

export function restoreVersion(version: Pick<VersionDto, 'id' | 'serverId' | 'createdAt'>): void {
  useRestoreUi.getState().open({ serverId: version.serverId, versionIds: [version.id], at: Date.parse(version.createdAt) });
}

export function openRestore(): void {
  useRestoreUi.getState().open({});
}

/** One file of a files version, back to the server ("Versiones en las copias", SDD §14.12). */
export function restoreFileVersion(version: Pick<VersionDto, 'id' | 'serverId' | 'createdAt'>, relativePath: string): void {
  useRestoreUi.getState().open({ serverId: version.serverId, versionIds: [version.id], at: Date.parse(version.createdAt), selection: [relativePath] });
}
