/**
 * The "Destinos" section of the Este Mac panel (SDD §14.3): every destination, Este Mac first,
 * with the tasks that use it as primary or as a copy. A task without targets keeps its copies on
 * the default destination (Este Mac), as the backend does.
 */
import type { PlanTargetDto } from '@/lib/contracts';
import type { DestinationDto } from '@/lib/contracts-destinations';

export interface MacDestinationRow {
  destination: DestinationDto;
  primaryOf: string[];
  copyOf: string[];
}

interface PlanLike {
  name: string;
  targets?: PlanTargetDto[];
}

export function macDestinations(destinations: readonly DestinationDto[], plans: readonly PlanLike[]): MacDestinationRow[] {
  const fallback = destinations.find((d) => d.isDefault)?.id;
  return [...destinations]
    .sort((a, b) => Number(b.isDefault) - Number(a.isDefault))
    .map((destination) => {
      const primaryOf: string[] = [];
      const copyOf: string[] = [];
      for (const plan of plans) {
        const targets = plan.targets && plan.targets.length > 0 ? plan.targets : fallback ? [{ destinationId: fallback, role: 'primary' as const }] : [];
        const target = targets.find((t) => t.destinationId === destination.id);
        if (target?.role === 'primary') primaryOf.push(plan.name);
        else if (target) copyOf.push(plan.name);
      }
      return { destination, primaryOf, copyOf };
    });
}

/** "shop, www +2": the first names and how many more. */
export function namesList(names: readonly string[], max = 2): string {
  const extra = names.length - max;
  return names.slice(0, max).join(', ') + (extra > 0 ? ` +${extra}` : '');
}
