import { afterEach, describe, expect, it } from 'vitest';
import { NAV_ROUTES, canGoBack, goBack, hashOf, navEntryOf, navigate, parseHash, useRoute } from './router';

afterEach(() => {
  window.history.replaceState(null, '', '/#/schematic');
  useRoute.setState({ route: 'schematic', param: null });
});

describe('router', () => {
  it('parses screens and detail views', () => {
    expect(parseHash('#/tasks')).toEqual({ route: 'tasks', param: null });
    expect(parseHash('#/tasks/01936f-a')).toEqual({ route: 'tasks', param: '01936f-a' });
    expect(parseHash('#/servers/abc')).toEqual({ route: 'servers', param: 'abc' });
    // Only the detail views take a parameter; anything unknown is the schematic.
    expect(parseHash('#/catalog/abc')).toEqual({ route: 'catalog', param: null });
    expect(parseHash('#/')).toEqual({ route: 'schematic', param: null });
    expect(parseHash('#nope')).toEqual({ route: 'schematic', param: null });
    expect(hashOf('tasks', 'a b')).toBe('#/tasks/a%20b');
    expect(hashOf('databases', 'srv/mysql/my db')).toBe('#/databases/srv/mysql/my%20db');
    expect(parseHash('#/databases/srv/mysql/my%20db')).toEqual({ route: 'databases', param: 'srv/mysql/my db' });
    expect(parseHash(hashOf('tasks', 'a b'))).toEqual({ route: 'tasks', param: 'a b' });
  });

  it('pushes an entry per screen so "Volver" walks back, and falls back when landing directly', () => {
    expect(canGoBack()).toBe(false);
    navigate('tasks');
    navigate('tasks', 'p1');
    expect(window.location.hash).toBe('#/tasks/p1');
    expect(useRoute.getState()).toEqual({ route: 'tasks', param: 'p1' });
    expect(canGoBack()).toBe(true);
    // Same screen again: replaced, not pushed.
    const depth = window.history.length;
    navigate('tasks', 'p1');
    expect(window.history.length).toBe(depth);

    window.history.replaceState(null, '', '/#/settings');
    useRoute.setState({ route: 'settings', param: null });
    expect(canGoBack()).toBe(false);
    goBack('schematic');
    expect(useRoute.getState().route).toBe('schematic');
    expect(window.location.hash).toBe('#/schematic');
  });

  it('marks «Servidores» for every view of its submenu (SDD §14.2)', () => {
    expect(NAV_ROUTES).toEqual(['schematic', 'tasks', 'catalog', 'servers', 'destinations', 'restore']);
    for (const r of ['servers', 'git', 'databases', 'containers'] as const) expect(navEntryOf(r)).toBe('servers');
    expect(navEntryOf('tasks')).toBe('tasks');
    expect(navEntryOf('settings')).toBeNull();
    expect(navEntryOf('notifications')).toBeNull();
  });
});
