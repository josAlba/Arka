/**
 * Minimal hash router: `#/tasks`, plus one optional parameter for the detail views
 * (`#/tasks/<planId>`, `#/servers/<serverId>`, `#/databases/<serverId>/<access>/<database>`: a
 * parameter may span several segments, each one encoded on its own).
 *
 * Every navigation pushes an entry, so the system back/forward (and "← Volver") walk the
 * screens the user visited. Each entry carries its depth in `history.state`: "Volver" goes
 * back only when there is an Arka screen behind; otherwise it lands on a fallback.
 */
import { create } from 'zustand';

export const ROUTES = ['schematic', 'containers', 'git', 'databases', 'tasks', 'catalog', 'servers', 'destinations', 'restore', 'settings', 'notifications'] as const;
export type Route = (typeof ROUTES)[number];

/**
 * Sections in the top navigation (settings lives behind the gear). `servers` is the «Servidores ▾»
 * entry: its submenu holds the views that work on the servers (`SERVER_ROUTES`, SDD §14.2).
 */
export const NAV_ROUTES: readonly Route[] = ['schematic', 'tasks', 'catalog', 'servers', 'destinations', 'restore'];

/** The views of the «Servidores ▾» submenu, in its order. */
export const SERVER_ROUTES: readonly Route[] = ['servers', 'git', 'databases', 'containers'];

/** The top-bar entry that wears the "you are here" mark for `route` (`null`: none of them). */
export function navEntryOf(route: Route): Route | null {
  if (SERVER_ROUTES.includes(route)) return 'servers';
  return NAV_ROUTES.includes(route) ? route : null;
}

/** Routes that take a parameter (their detail view). */
const WITH_PARAM: readonly Route[] = ['tasks', 'servers', 'databases'];

export interface Location {
  route: Route;
  /** The id of the detail view (`null` = the screen itself). */
  param: string | null;
}

/** Parses `#/tasks/abc` (also `#tasks`, `#/`); anything unknown is the schematic. */
export function parseHash(hash: string): Location {
  const [head = '', ...rest] = hash.replace(/^#\/?/, '').split('/');
  const route = ROUTES.find((r) => r === head) ?? 'schematic';
  const raw = rest.filter((x) => x !== '').map(safeDecode);
  const param = WITH_PARAM.includes(route) && raw.length > 0 && !raw.includes(null) ? raw.join('/') : null;
  return { route, param };
}

export function hashOf(route: Route, param: string | null = null): string {
  return param && WITH_PARAM.includes(route) ? `#/${route}/${param.split('/').map(encodeURIComponent).join('/')}` : `#/${route}`;
}

function safeDecode(raw: string): string | null {
  try {
    return decodeURIComponent(raw);
  } catch {
    return null;
  }
}

function current(): Location {
  if (typeof window === 'undefined') return { route: 'schematic', param: null };
  return parseHash(window.location.hash);
}

export const useRoute = create<Location>()(() => current());

/** Depth of the current entry among Arka's own (0 = the first screen of the session). */
function depth(): number {
  const state: unknown = typeof window === 'undefined' ? null : window.history.state;
  if (state && typeof state === 'object' && 'arkaDepth' in state && typeof state.arkaDepth === 'number') return state.arkaDepth;
  return 0;
}

export function navigate(route: Route, param: string | null = null, options: { replace?: boolean } = {}): void {
  const next: Location = { route, param: WITH_PARAM.includes(route) ? param : null };
  if (typeof window !== 'undefined') {
    const url = `${window.location.pathname}${window.location.search}${hashOf(next.route, next.param)}`;
    const here = useRoute.getState();
    if (options.replace || (here.route === next.route && here.param === next.param)) {
      window.history.replaceState({ arkaDepth: depth() }, '', url);
    } else {
      window.history.pushState({ arkaDepth: depth() + 1 }, '', url);
    }
  }
  useRoute.setState(next);
}

/** Whether "Volver" can go back to an Arka screen (and not out of the app). */
export function canGoBack(): boolean {
  return depth() > 0;
}

/** "← Volver": the previous screen, or `fallback` when the user landed here directly. */
export function goBack(fallback: Route = 'schematic', fallbackParam: string | null = null): void {
  if (typeof window !== 'undefined' && canGoBack()) {
    window.history.back();
    return;
  }
  navigate(fallback, fallbackParam, { replace: true });
}

if (typeof window !== 'undefined') {
  const sync = () => useRoute.setState(current());
  window.addEventListener('hashchange', sync);
  window.addEventListener('popstate', sync);
}
