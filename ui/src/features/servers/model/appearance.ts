/**
 * Draft of the appearance edited in the server editor and the group dialog: the OWN colour
 * and icon (`null` = inherit / default), never the inherited ones.
 */
import type { AppearanceDto, IconRef, IdentityColor, ServerDto, ServerGroupDto } from '@/lib/contracts';

export interface AppearanceDraft {
  color: IdentityColor | null;
  icon: IconRef | null;
}

export function draftOf(appearance: AppearanceDto | undefined): AppearanceDraft {
  return { color: appearance?.color ?? null, icon: appearance?.icon ?? null };
}

export function draftToAppearance(draft: AppearanceDraft): AppearanceDto {
  return { ...(draft.color ? { color: draft.color } : {}), ...(draft.icon ? { icon: draft.icon } : {}) };
}

export function sameDraft(a: AppearanceDraft, b: AppearanceDraft): boolean {
  return JSON.stringify(draftToAppearance(a)) === JSON.stringify(draftToAppearance(b));
}

/** The appearance a server has today (its own colour and icon, not the inherited ones). */
export function serverDraft(server: ServerDto | undefined): AppearanceDraft {
  if (!server) return { color: null, icon: null };
  return draftOf({
    ...(server.identity.source === 'own' && server.identity.color ? { color: server.identity.color } : {}),
    ...(server.identity.icon ? { icon: server.identity.icon } : {}),
  });
}

/** The appearance a group has today (its own colour and icon). */
export function groupDraft(group: ServerGroupDto): AppearanceDraft {
  return draftOf({
    ...(group.identity.source === 'own' && group.identity.color ? { color: group.identity.color } : {}),
    ...(group.identity.icon ? { icon: group.identity.icon } : {}),
  });
}

