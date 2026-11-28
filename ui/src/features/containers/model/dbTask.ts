/** The backup task of a database inside a container (RF-33). Pure. */
import { DEFAULT_OPTIONS } from '@/features/tasks/model/draft';
import type { PlanInputDto, ScheduleDto } from '@/lib/contracts';
import type { ContainerDbEngine } from '@/lib/contracts-containers';
import { RETENTION_PRESETS } from '@/lib/retention-format';

export type SchedulePreset = 'manual' | 'daily';
const SCHEDULES: Record<SchedulePreset, ScheduleDto> = { manual: { kind: 'manual' }, daily: { kind: 'cron', expression: '0 3 * * *' } };

/** The task of a database inside a container (`access: 'docker'`). */
export function dbTaskInput(args: {
  serverId: string;
  container: string;
  engine: ContainerDbEngine;
  user: string;
  database: string;
  name: string;
  schedule: SchedulePreset;
}): PlanInputDto {
  return {
    name: args.name.trim(),
    serverId: args.serverId,
    source: {
      kind: 'database',
      access: 'docker',
      database: args.database,
      selection: { all: true, tables: [], structureOnly: [] },
      container: { name: args.container, engine: args.engine, user: args.user.trim() },
    },
    schedule: SCHEDULES[args.schedule],
    retention: { ...RETENTION_PRESETS.basic },
    options: { ...DEFAULT_OPTIONS },
    enabled: true,
  };
}
