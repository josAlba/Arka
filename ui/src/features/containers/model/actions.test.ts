import { describe, expect, it } from 'vitest';
import { CONTAINER_ACTIONS, type ContainerState } from '@/lib/contracts-containers';
import { actionsFor, confirmationMatches, defaultDbUser, needsTypedName, suggestedTaskName, warnsAboutBackups } from './actions';

describe('container actions', () => {
  it('offers only the actions that make sense in each state', () => {
    const table: Record<ContainerState, string[]> = {
      running: ['restart', 'stop'],
      restarting: ['restart', 'stop'],
      created: ['start'],
      exited: ['start'],
      paused: [],
      dead: [],
    };
    for (const [state, expected] of Object.entries(table)) expect(actionsFor(state as ContainerState)).toEqual(expected);
    // Every offered action is one the backend knows.
    for (const state of Object.keys(table) as ContainerState[]) for (const a of actionsFor(state)) expect(CONTAINER_ACTIONS).toContain(a);
  });

  it('stop and restart need the container name typed; start is a plain confirm', () => {
    expect(needsTypedName('stop')).toBe(true);
    expect(needsTypedName('restart')).toBe(true);
    expect(needsTypedName('start')).toBe(false);
    expect(confirmationMatches('stop', '', 'shop-db')).toBe(false);
    expect(confirmationMatches('stop', 'shop-d', 'shop-db')).toBe(false);
    expect(confirmationMatches('stop', 'SHOP-DB', 'shop-db')).toBe(false);
    expect(confirmationMatches('restart', '  shop-db ', 'shop-db')).toBe(true);
    expect(confirmationMatches('start', '', 'shop-db')).toBe(true);
  });

  it('warns about the backup tasks only when stopping', () => {
    const plans = [{ planId: 'p', name: 'shop (shop-db)', database: 'shop' }];
    expect(warnsAboutBackups('stop', plans)).toBe(true);
    expect(warnsAboutBackups('restart', plans)).toBe(false);
    expect(warnsAboutBackups('stop', [])).toBe(false);
  });

  it('defaults of a database task', () => {
    expect(defaultDbUser('mysql')).toBe('root');
    expect(defaultDbUser('postgres')).toBe('postgres');
    expect(suggestedTaskName('shop', 'shop-db')).toBe('shop (shop-db)');
  });
});
