/** The engines of the Bases de datos tab and how their databases are named. */
import { useTranslation } from 'react-i18next';
import { MONGO_ALL_DATABASES, REDIS_SOURCE } from '@/lib/contracts';
import type { DbEngineKind } from '@/lib/contracts-databases';

export const ENGINES: readonly DbEngineKind[] = ['mysql', 'postgres', 'sqlite', 'mongodb', 'redis'];

/** "Todas las bases de datos" for the whole MongoDB instance, "Instancia Redis" for Redis; else its name. */
export function useDatabaseLabel(): (engine: DbEngineKind, database: string) => string {
  const { t } = useTranslation('databases');
  return (engine, database) =>
    engine === 'mongodb' && database === MONGO_ALL_DATABASES ? t('allDatabases') : engine === 'redis' && database === REDIS_SOURCE ? t('redisInstance') : database;
}
