/**
 * Extension points of the server panel (SDD §14.3, PLAN-FASES "G-panel").
 *
 * The panel draws its fixed sections (status, accesses with their locks, tasks) and then
 * whatever the features plug in here:
 *
 * - **Sections** (`SERVER_PANEL_SECTIONS`): a block between "Tareas" and the actions, e.g.
 *   "Repositorios" (G-git). Render a `<ServerPanelSection>` (from `slotKit.tsx`) (title + body) or `null` when
 *   it does not apply to the server.
 * - **Actions** (`SERVER_PANEL_ACTIONS`): a button of the footer, e.g. "Explorar ficheros"
 *   (G-files), "Abrir terminal" (G-term) and "Restaurar servidor a un momento…". Render a
 *   `<ServerPanelAction>`; when it cannot be used on this server, render it `disabled` with
 *   the reason (never hide it: the user learns what each access allows).
 *
 * How to plug in: add one import and one entry to the array (sorted by `order`). Components
 * receive the [`ServerPanelContext`] and may use any hook. Keep their texts in the
 * feature's own i18n.
 *
 * ```tsx
 * // G-git
 * import { RepositoriesSection } from '@/features/git/components/RepositoriesSection';
 * export const SERVER_PANEL_SECTIONS = [{ id: 'repositories', order: 20, Component: RepositoriesSection }];
 * // G-term
 * import { OpenTerminalAction } from '@/features/terminal/components/OpenTerminalAction';
 * … { id: 'terminal', order: 20, Component: OpenTerminalAction },
 * ```
 */
import { ExploreFilesAction } from '@/features/files/components/ExploreFilesAction';
import { RepositoriesSection } from '@/features/git/components/RepositoriesSection';
import { OpenTerminalAction } from '@/features/terminal/components/OpenTerminalAction';
import { RestoreServerAction } from './builtinActions';
import { SpaceSection } from '@/features/alerts/space/SpaceSection';
import type { ServerPanelSlot } from './slotKit';

export type { ServerPanelContext, ServerPanelSlot, ServerPanelSlotProps } from './slotKit';
export { ServerPanelAction, ServerPanelSection } from './slotKit';

/**
 * Buttons of the footer. Reserved: `terminal` (G-term, order 20) and `repositories`
 * actions belong to G-git's section, not here.
 */
export const SERVER_PANEL_ACTIONS: ServerPanelSlot[] = [
  { id: 'files', order: 10, Component: ExploreFilesAction },
  { id: 'terminal', order: 20, Component: OpenTerminalAction },
  { id: 'restore', order: 40, Component: RestoreServerAction },
];

/** Sections after "Tareas": `space` (G-alerts, order 10) and `repositories` (G-git, order 20). */
export const SERVER_PANEL_SECTIONS: ServerPanelSlot[] = [
  { id: 'space', order: 10, Component: SpaceSection },
  { id: 'repositories', order: 20, Component: RepositoriesSection },
];

export const bySlotOrder = (a: ServerPanelSlot, b: ServerPanelSlot) => a.order - b.order;

