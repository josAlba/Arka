/**
 * "Crear tarea de copia" from a database container (RF-33): engine, login (typed by the
 * user: Arka never reads the container's environment), a test that lists the databases
 * through `docker exec`, then a task with a simple schedule and the "Básico" retention.
 * The password goes to the keychain (`SetContainerDbCredentials`) before the task exists.
 */
import { useQueryClient } from '@tanstack/react-query';
import { CircleCheck, DatabaseBackup, KeyRound, PlugZap, TriangleAlert } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Button, Dialog, Field, INPUT_CLASS, Segmented, TextInput } from '@/design-system/primitives';
import type { ContainerDatabaseDto, ContainerDbEngine, ContainerDto } from '@/lib/contracts-containers';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCreatePlan } from '@/lib/ipc';
import { containerKeys, useListContainerDatabases, useSetContainerDbCredentials } from '@/lib/ipc-containers';
import { useToasts } from '@/shell/toasts';
import { useContainerErrorText } from '../../hooks/useContainerErrorText';
import { defaultDbUser, suggestedTaskName } from '../../model/actions';
import { dbTaskInput, type SchedulePreset } from '../../model/dbTask';
import { RichText } from './RichText';

export function CreateDbTaskDialog({ container, engine: guessed, onClose }: { container: ContainerDto; engine: ContainerDbEngine; onClose(): void }) {
  const { t } = useTranslation('containers');
  const locale = useLocale();
  const errorText = useContainerErrorText();
  const toast = useToasts((s) => s.push);
  const list = useListContainerDatabases();
  const credentials = useSetContainerDbCredentials();
  const create = useCreatePlan();
  const queryClient = useQueryClient();
  const [engine, setEngine] = useState<ContainerDbEngine>(guessed);
  const [user, setUser] = useState(defaultDbUser(guessed));
  const [userTouched, setUserTouched] = useState(false);
  const [password, setPassword] = useState('');
  const [databases, setDatabases] = useState<ContainerDatabaseDto[] | null>(null);
  const [database, setDatabase] = useState('');
  const [name, setName] = useState('');
  const [nameTouched, setNameTouched] = useState(false);
  const [schedule, setSchedule] = useState<SchedulePreset>('daily');
  const saving = credentials.isPending || create.isPending;
  const taskName = nameTouched ? name : database ? suggestedTaskName(database, container.name) : '';
  const ready = Boolean(databases && database && taskName.trim() && user.trim() && password) && !saving;

  const changeEngine = (next: ContainerDbEngine) => {
    setEngine(next);
    if (!userTouched) setUser(defaultDbUser(next));
    setDatabases(null);
    setDatabase('');
  };
  // A different login invalidates the list it produced.
  const loginChanged = () => {
    setDatabases(null);
    setDatabase('');
    list.reset();
  };

  const test = () =>
    list.mutate(
      { serverId: container.serverId, name: container.name, engine, user: user.trim(), password },
      {
        onSuccess: (found) => {
          setDatabases(found);
          setDatabase((current) => (found.some((d) => d.name === current) ? current : (found[0]?.name ?? '')));
        },
      },
    );

  const submit = async () => {
    if (!ready) return;
    try {
      await credentials.mutateAsync({ serverId: container.serverId, name: container.name, user: user.trim(), password });
      await create.mutateAsync(dbTaskInput({ serverId: container.serverId, container: container.name, engine, user, database, name: taskName, schedule }));
      // The detail lists the tasks of the container ("La tarea … copia una base de datos").
      void queryClient.invalidateQueries({ queryKey: containerKeys.all });
      toast({ tone: 'ok', text: t('dbTask.created', { name: taskName.trim() }), action: { label: t('backups.open'), run: () => navigate('tasks') } });
      onClose();
    } catch {
      // Shown below from the mutation that failed.
    }
  };
  const failed = credentials.error ?? create.error;

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && !saving && onClose()}
      size="md"
      icon={<DatabaseBackup size={17} aria-hidden />}
      title={t('dbTask.title')}
      description={<RichText text={t('dbTask.description', { name: container.name })} />}
      modalLock={saving}
      footer={
        <>
          <Button variant="ghost" disabled={saving} onClick={onClose}>
            {t('dbTask.cancel')}
          </Button>
          <Button variant="primary" disabled={!ready} onClick={() => void submit()} data-testid="db-task-create">
            {saving ? t('dbTask.creating') : t('dbTask.create')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4" data-testid="db-task-dialog">
        <Field label={t('dbTask.engine')}>
          {() => (
            <Segmented
              label={t('dbTask.engine')}
              value={engine}
              onChange={changeEngine}
              options={(['mysql', 'postgres'] as const).map((e) => ({ value: e, label: t(`dbTask.engines.${e}`) }))}
            />
          )}
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label={t('dbTask.user')}>
            {({ id }) => (
              <TextInput
                id={id}
                mono
                autoComplete="off"
                spellCheck={false}
                value={user}
                onChange={(e) => {
                  setUser(e.target.value);
                  setUserTouched(true);
                  loginChanged();
                }}
              />
            )}
          </Field>
          <Field label={t('dbTask.password')}>
            {({ id }) => (
              <TextInput
                id={id}
                type="password"
                autoComplete="new-password"
                leading={<KeyRound size={13} />}
                value={password}
                onChange={(e) => {
                  setPassword(e.target.value);
                  loginChanged();
                }}
                onKeyDown={(e) => e.key === 'Enter' && password && user.trim() && test()}
              />
            )}
          </Field>
        </div>
        <p className="-mt-2 text-xs leading-relaxed text-fg-3">{t('dbTask.credentialsHint')}</p>
        <div className="flex flex-wrap items-center gap-3">
          <Button icon={<PlugZap size={14} />} disabled={!user.trim() || !password || list.isPending} onClick={test} data-testid="db-task-test">
            {list.isPending ? t('dbTask.testing') : t('dbTask.test')}
          </Button>
          {databases && (
            <span className="flex items-center gap-1.5 text-sm text-ok" role="status">
              <CircleCheck size={14} aria-hidden />
              {t('dbTask.tested', { count: databases.length })}
            </span>
          )}
          {list.isError && (
            <span className="flex items-center gap-1.5 text-sm text-err" role="alert">
              <TriangleAlert size={14} aria-hidden />
              {errorText(list.error)}
            </span>
          )}
        </div>
        <Field label={t('dbTask.database')}>
          {({ id }) => (
            <select
              id={id}
              className={INPUT_CLASS}
              disabled={!databases}
              value={database}
              onChange={(e) => setDatabase(e.target.value)}
              data-testid="db-task-database"
            >
              {!databases && <option value="">{t('dbTask.databasePlaceholder')}</option>}
              {databases?.map((d) => (
                <option key={d.name} value={d.name}>
                  {d.sizeBytes !== undefined ? `${d.name} · ${formatBytes(d.sizeBytes, locale)}` : d.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label={t('dbTask.name')}>
          {({ id }) => (
            <TextInput
              id={id}
              value={taskName}
              disabled={!databases}
              onChange={(e) => {
                setName(e.target.value);
                setNameTouched(true);
              }}
            />
          )}
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label={t('dbTask.schedule')}>
            {() => (
              <Segmented
                label={t('dbTask.schedule')}
                value={schedule}
                onChange={setSchedule}
                options={(['manual', 'daily'] as const).map((s) => ({ value: s, label: t(`dbTask.schedules.${s}`) }))}
              />
            )}
          </Field>
          <Field label={t('dbTask.retention')} hint={t('dbTask.retentionHint')}>
            {() => <p className="flex h-8 items-center text-sm text-fg-1">{t('dbTask.retentionBasic')}</p>}
          </Field>
        </div>
        {failed && (
          <p className="flex items-start gap-2 text-sm text-err" role="alert">
            <TriangleAlert size={14} className="mt-0.5 shrink-0" aria-hidden />
            {t('dbTask.failed', { reason: errorText(failed) })}
          </p>
        )}
      </div>
    </Dialog>
  );
}
