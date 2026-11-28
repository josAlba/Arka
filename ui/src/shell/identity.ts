/**
 * Helpers of the identity of servers and groups (SDD §6.10.1): default icons, the icon or
 * image of an `IconRef`, the problem badge of a state and the identity of a server by id.
 */
import { HardDrive, Layers, Server, type LucideIcon } from 'lucide-react';
import type { AvatarBadge } from '@/design-system/IdentityAvatar';
import { libraryIcon } from '@/design-system/iconLibrary';
import type { AccessKind, IconRef, IdentityDto, LineState } from '@/lib/contracts';
import { imageUrl, useServers } from '@/lib/ipc';

export type IdentityKind = 'server' | 'group';

/** Default icon of a server (by its accesses) or of a group. */
export function defaultIcon(kind: IdentityKind, accesses?: readonly AccessKind[]): LucideIcon {
  if (kind === 'group') return Layers;
  if (accesses && accesses.length > 0 && accesses.every((a) => a === 'local')) return HardDrive;
  return Server;
}

/** The library component or the image URL of an icon. */
export function resolveIcon(icon: IconRef | undefined, fallback: LucideIcon): { Icon: LucideIcon; src?: string } {
  if (!icon) return { Icon: fallback };
  if (icon.kind === 'image') return { Icon: fallback, src: imageUrl(icon.id) };
  return { Icon: libraryIcon(icon.key) ?? fallback };
}

/** The corner badge of an aggregated state (problems only). */
export function stateBadge(state: LineState | undefined): AvatarBadge | null {
  if (state === 'error') return 'error';
  if (state === 'warning') return 'warning';
  if (state === 'offline') return 'offline';
  return null;
}

/** The resolved identity of a server, from the cached `ListServers` (registry rows). */
export function useServerIdentity(serverId: string | undefined): { identity: IdentityDto; accesses: readonly AccessKind[] } | undefined {
  const servers = useServers();
  const server = serverId ? servers.data?.find((s) => s.id === serverId) : undefined;
  return server ? { identity: server.identity, accesses: server.accesses } : undefined;
}

