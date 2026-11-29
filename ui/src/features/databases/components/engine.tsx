/** The icon of the engine of a row of the Bases de datos tab (a container has its own). */
import { Container, Database, FileBox, Layers, Zap } from 'lucide-react';
import type { DbEngineKind } from '@/lib/contracts-databases';

const ICON: Record<DbEngineKind, typeof Database> = {
  mysql: Database,
  postgres: Database,
  sqlite: FileBox,
  mongodb: Layers,
  redis: Zap,
};

export function EngineIcon({ engine, container, size }: { engine: DbEngineKind; container?: boolean; size: number }) {
  const Icon = container ? Container : ICON[engine];
  return <Icon size={size} aria-hidden />;
}
