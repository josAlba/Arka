/** Step 2 — what is copied: a database (tables) or files (folder + globs). Read-only when editing. */
import { Copy, Database, FileBox, Folder, Lock, Server } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Segmented } from '@/design-system/primitives';
import type { FileSelectionPreviewDto, ServerDto } from '@/lib/contracts';
import type { DraftAction } from '../../hooks/useWizardDraft';
import { accessFor, canDbServer, canSqlite, kindsOf, type WizardDraft } from '../../model/draft';
import { DbExplorer } from './DbExplorer';
import { SqliteSource } from './SqliteSource';
import { FilesSource } from './FilesSource';
import { StepHeader } from './StepHeader';

export function StepResource({
  server,
  draft,
  dispatch,
  preview,
  readOnly,
  onDuplicate,
}: {
  server: ServerDto | undefined;
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
  preview: FileSelectionPreviewDto | undefined;
  readOnly: boolean;
  onDuplicate?: () => void;
}) {
  const { t } = useTranslation();
  if (!server) return null;
  const kinds = kindsOf(server.accesses);
  const access = accessFor(draft.kind, server.accesses, draft.sqlite);
  const both = canDbServer(server.accesses) && canSqlite(server.accesses);

  if (readOnly) return <ReadOnlyResource draft={draft} onDuplicate={onDuplicate} />;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <StepHeader
        title={t('tasks.wizard.resource.title')}
        aside={
          <Segmented
            label={t('tasks.wizard.resource.kindLabel')}
            value={draft.kind}
            onChange={(kind) => {
              dispatch({ type: 'kind', kind });
              // Without a database server, a database is a SQLite file.
              if (kind === 'database' && !canDbServer(server.accesses)) dispatch({ type: 'sqlite', on: true });
            }}
            options={[
              {
                value: 'database',
                label: t('tasks.wizard.resource.database'),
                icon: <Database size={14} aria-hidden />,
                disabled: !kinds.includes('database'),
              },
              {
                value: 'files',
                label: t('tasks.wizard.resource.files'),
                icon: <Folder size={14} aria-hidden />,
                disabled: !kinds.includes('files'),
              },
            ]}
          />
        }
      />
      {!access ? (
        <p className="text-sm text-fg-3">{t('tasks.wizard.issues.kindUnavailable')}</p>
      ) : draft.kind === 'database' ? (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
          {both && (
            <Segmented
              label={t('tasks.wizard.resource.engineLabel')}
              size="sm"
              className="self-start"
              value={draft.sqlite ? 'sqlite' : 'server'}
              onChange={(v) => dispatch({ type: 'sqlite', on: v === 'sqlite' })}
              options={[
                { value: 'server', label: t('tasks.wizard.resource.dbServer'), icon: <Server size={13} aria-hidden /> },
                { value: 'sqlite', label: t('tasks.wizard.resource.sqliteFile'), icon: <FileBox size={13} aria-hidden /> },
              ]}
            />
          )}
          {draft.sqlite ? (
            <SqliteSource key={`${server.id}:${access}`} serverId={server.id} access={access} draft={draft} dispatch={dispatch} />
          ) : (
            <DbExplorer key={server.id} serverId={server.id} access={access} draft={draft} dispatch={dispatch} />
          )}
        </div>
      ) : (
        <FilesSource key={server.id} serverId={server.id} access={access} draft={draft} dispatch={dispatch} preview={preview} />
      )}
    </div>
  );
}

function ReadOnlyResource({ draft, onDuplicate }: { draft: WizardDraft; onDuplicate: (() => void) | undefined }) {
  const { t } = useTranslation();
  const Icon = draft.kind === 'database' ? Database : Folder;
  return (
    <div>
      <StepHeader title={t('tasks.wizard.resource.title')} />
      <div className="flex items-center gap-4 rounded-lg border border-border-1 bg-bg-2 p-5">
        <span className="grid size-11 place-items-center rounded-md bg-hover text-fg-2">
          <Icon size={20} aria-hidden />
        </span>
        <div className="min-w-0">
          <p className={draft.kind === 'files' || draft.sqlite ? 'num text-lg font-semibold' : 'text-xl font-semibold tracking-[-0.02em]'}>
            {draft.kind === 'database' ? (draft.sqlite ? draft.sqlitePath : draft.database) : draft.root}
          </p>
          <p className="mt-0.5 text-sm text-fg-3">
            {draft.kind === 'database'
              ? draft.allTables
                ? t('tasks.wizard.summary.allTables')
                : t('tasks.wizard.summary.someTables', { count: draft.tables.length })
              : [...draft.include, ...draft.exclude.map((g) => `!${g}`)].join('  ') || t('common.all')}
          </p>
        </div>
      </div>
      <div className="mt-4 flex items-start gap-3 rounded-md border border-border-1 bg-hover/50 p-4">
        <Lock size={16} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
        <div>
          <p className="text-sm font-semibold text-fg-1">{t('tasks.wizard.resource.readOnlyTitle')}</p>
          <p className="mt-1 max-w-[62ch] text-sm leading-relaxed text-fg-2">{t('tasks.wizard.resource.readOnlyBody')}</p>
          {onDuplicate && (
            <Button size="sm" className="mt-3" icon={<Copy size={13} aria-hidden />} onClick={onDuplicate}>
              {t('tasks.actions.duplicate')}
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}
