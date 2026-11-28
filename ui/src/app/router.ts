/** Minimal hash router (#/tasks): top-level routes, no nesting yet. */
import { create } from 'zustand';

export const ROUTES = ['schematic', 'containers', 'tasks', 'catalog', 'servers', 'destinations', 'restore', 'settings', 'notifications'] as const;
export type Route = (typeof ROUTES)[number];

/** Sections in the top navigation (settings lives behind the gear). */
export const NAV_ROUTES: readonly Route[] = ['schematic', 'containers', 'tasks', 'catalog', 'servers', 'destinations', 'restore'];

function fromHash(): Route {
  if (typeof window === 'undefined') return 'schematic';
  const raw = window.location.hash.replace(/^#\/?/, '');
  return ROUTES.find((r) => r === raw) ?? 'schematic';
}

export const useRoute = create<{ route: Route }>()(() => ({ route: fromHash() }));

export function navigate(route: Route): void {
  if (typeof window !== 'undefined') window.history.replaceState(null, '', `${window.location.pathname}${window.location.search}#/${route}`);
  useRoute.setState({ route });
}

if (typeof window !== 'undefined') {
  window.addEventListener('hashchange', () => useRoute.setState({ route: fromHash() }));
}
