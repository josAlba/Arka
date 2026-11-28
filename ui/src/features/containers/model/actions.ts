/**
 * The actions on a container (RF-32, SDD §14.8): which ones make sense in each state and
 * how they are confirmed. Pure.
 */
import type { ContainerAction, ContainerDbEngine, ContainerState } from '@/lib/contracts-containers';

/** The actions offered for a state, in the order of the buttons. */
export function actionsFor(state: ContainerState): ContainerAction[] {
  switch (state) {
    case 'running':
    case 'restarting':
      return ['restart', 'stop'];
    case 'created':
    case 'exited':
      return ['start'];
    // Paused (needs an unpause, not offered) and dead (Docker cannot start it).
    case 'paused':
    case 'dead':
      return [];
  }
}

/** Stopping or restarting interrupts the service: the user types the container name. */
export function needsTypedName(action: ContainerAction): boolean {
  return action !== 'start';
}

/** The typed confirmation matches the container name (exactly, spaces around ignored). */
export function confirmationMatches(action: ContainerAction, typed: string, name: string): boolean {
  return !needsTypedName(action) || typed.trim() === name;
}

/** Stopping a container whose databases are copied makes those copies fail. */
export function warnsAboutBackups(action: ContainerAction, plans: readonly unknown[]): boolean {
  return action === 'stop' && plans.length > 0;
}

/** The default login of a database engine inside its official image. */
export function defaultDbUser(engine: ContainerDbEngine): string {
  return engine === 'postgres' ? 'postgres' : 'root';
}

/** "shop (shop-db)": the suggested name of a task. */
export function suggestedTaskName(database: string, container: string): string {
  return `${database} (${container})`;
}
