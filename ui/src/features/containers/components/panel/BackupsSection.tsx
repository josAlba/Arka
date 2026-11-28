/**
 * The backups of a database container (RF-33): the tasks that already dump one of its
 * databases and "Crear tarea de copia".
 */
import { DatabaseBackup, Plus } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Button } from '@/design-system/primitives';
import type { ContainerBackupPlanRefDto, ContainerDbEngine, ContainerDto } from '@/lib/contracts-containers';
import { CreateDbTaskDialog } from './CreateDbTaskDialog';
import { Section } from './Section';

export function BackupsSection({ container, engine, plans }: { container: ContainerDto; engine?: ContainerDbEngine; plans: readonly ContainerBackupPlanRefDto[] }) {
  const { t } = useTranslation('containers');
  const [creating, setCreating] = useState(false);
  return (
    <Section title={t('backups.title')} icon={<DatabaseBackup size={12} aria-hidden />} testId="container-backups">
      {plans.length > 0 ? (
        <ul className="flex flex-col gap-1">
          {plans.map((p) => (
            <li key={p.planId}>
              <button
                type="button"
                className="flex w-full items-center justify-between gap-2 rounded-sm px-2 py-1 text-left text-sm text-fg-1 transition-colors hover:bg-hover"
                onClick={() => navigate('tasks')}
                title={t('backups.open')}
              >
                <span className="truncate font-medium">{p.name}</span>
                <span className="shrink-0 font-mono text-xs text-fg-3">{p.database}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="text-sm text-fg-3">{t('backups.none')}</p>
      )}
      {engine && (
        <div>
          <Button size="sm" icon={<Plus size={13} aria-hidden />} onClick={() => setCreating(true)} data-testid="container-create-task">
            {t('backups.create')}
          </Button>
        </div>
      )}
      {creating && engine && <CreateDbTaskDialog container={container} engine={engine} onClose={() => setCreating(false)} />}
    </Section>
  );
}
