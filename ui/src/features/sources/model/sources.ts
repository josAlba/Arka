/** Pure helpers of the extra sources (RF-56, RF-57, RF-58). */
import type { AccessKind, DockerVolumeDto } from '@/lib/contracts';
import { MONGO_ALL_DATABASES } from '@/lib/contracts';

/** "shop-web (en marcha), shop-worker" — running ones first. */
export function volumeUsers(v: Pick<DockerVolumeDto, 'users'>): string {
  return [...v.users]
    .sort((a, b) => Number(b.running) - Number(a.running) || a.name.localeCompare(b.name))
    .map((u) => u.name)
    .join(', ');
}

/** The running containers a copy of the volume would pause. */
export function pausedBy(v: Pick<DockerVolumeDto, 'users'>): string[] {
  return v.users.filter((u) => u.running).map((u) => u.name);
}

/** The label of a database of a source: the whole MongoDB instance has a name of its own. */
export function databaseLabel(access: AccessKind | null, name: string, allLabel: string): string {
  return access === 'mongo' && name === MONGO_ALL_DATABASES ? allLabel : name;
}

/** A Redis copy is always the whole RDB: no table selection. */
export function selectsTables(access: AccessKind | null): boolean {
  return access !== 'redis';
}

/** The file of a database dump inside a version, by engine. */
export function dumpEntryName(engine: 'mysql' | 'postgres' | 'mongodb' | 'redis' | 'sqlite' | undefined, database: string): string {
  if (engine === 'mongodb') return database === MONGO_ALL_DATABASES ? 'all.archive.gz' : `${database}.archive.gz`;
  if (engine === 'redis') return 'dump.rdb';
  return `${database}.sql`;
}
