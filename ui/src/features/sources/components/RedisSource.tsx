/**
 * Task wizard, Recurso with a Redis access (RF-57): the source is always the whole RDB
 * (`redis`), so there is nothing to pick; it shows the logical databases and their keys.
 */
import { Info, Zap } from 'lucide-react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { Skeleton } from '@/design-system/primitives';
import { REDIS_SOURCE } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useBrowseSource } from '@/lib/ipc';
import type { DraftAction } from '@/features/tasks/hooks/useWizardDraft';
import type { WizardDraft } from '@/features/tasks/model/draft';

export function RedisSource({ serverId, draft, dispatch }: { serverId: string; draft: WizardDraft; dispatch: (a: DraftAction) => void }) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const locale = useLocale();
  const dbs = useBrowseSource({ serverId, access: 'redis' });
  const keyspaces = useBrowseSource({ serverId, access: 'redis', path: REDIS_SOURCE });
  const db = dbs.data?.kind === 'databases' ? dbs.data.databases[0] : undefined;
  const list = keyspaces.data?.kind === 'tables' ? keyspaces.data.tables : [];
  useEffect(() => {
    if (draft.database !== REDIS_SOURCE) dispatch({ type: 'database', database: REDIS_SOURCE });
  }, [draft.database, dispatch]);
  return (
    <div className="flex flex-col gap-4" data-testid="redis-source">
      <div className="flex items-center gap-4 rounded-lg border border-border-1 bg-bg-2 p-5">
        <span className="grid size-11 place-items-center rounded-md bg-hover text-fg-2">
          <Zap size={20} aria-hidden />
        </span>
        <div className="min-w-0">
          <p className="text-lg font-semibold">{ts('redis.source')}</p>
          <p className="num mt-0.5 text-sm text-fg-3">
            {dbs.isPending ? '…' : db?.sizeBytes !== undefined ? formatBytes(db.sizeBytes, locale) : '—'}
          </p>
        </div>
      </div>
      {dbs.isError && <p className="text-sm text-err">{t('tasks.wizard.resource.loadError', { message: errorText(t, dbs.error) })}</p>}
      <ul className="flex flex-col gap-1 rounded-lg border border-border-1 bg-bg-2/60 p-2" aria-label={ts('report.keyspaces')}>
        {keyspaces.isPending && <Skeleton className="h-9" />}
        {list.map((k) => (
          <li key={k.name} className="flex items-center justify-between rounded-md px-3 py-1.5 text-sm hover:bg-hover">
            <span className="num font-medium">{k.name}</span>
            <span className="num text-xs text-fg-2">{ts('redis.keys', { count: k.rows ?? 0 })}</span>
          </li>
        ))}
      </ul>
      <p className="flex items-start gap-2 text-xs leading-relaxed text-fg-3">
        <Info size={13} className="mt-0.5 shrink-0" aria-hidden />
        {ts('redis.wholeRdb')}
      </p>
    </div>
  );
}
