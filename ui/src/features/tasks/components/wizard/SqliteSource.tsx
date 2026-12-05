/**
 * A SQLite database file as the source (ADR-007, SDD §11.2): its path (typed or picked in the
 * folders of the server, where `.sqlite`, `.db` and `.sqlite3` files are marked) and, once it
 * is a database, its tables with the same selection as a database server.
 */
import { ArrowUp, Database, File, Folder, Info } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Skeleton } from '@/design-system/primitives';
import type { AccessKind, FileEntryDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useBrowseSource } from '@/lib/ipc';
import type { DraftAction } from '../../hooks/useWizardDraft';
import { fileNameOf, type WizardDraft } from '../../model/draft';
import { looksLikeSqlite } from '../../model/sqlite';
import { isAbsolutePath, normalizeRoot, parentOf } from '../../model/paths';
import { Tables } from './DbExplorer';

export function SqliteSource({
  serverId,
  access,
  draft,
  dispatch,
}: {
  serverId: string;
  access: AccessKind;
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const path = normalizeRoot(draft.sqlitePath.trim());
  const [dir, setDir] = useState(() => (isAbsolutePath(path) ? parentOf(path) : '/'));
  const listing = useBrowseSource({ serverId, access, path: dir });
  const entries = listing.data?.kind === 'directory' ? listing.data.entries : [];
  const name = fileNameOf(path);
  const where = access === 'local' ? t('tasks.wizard.resource.sqlite.thisComputer') : t('tasks.wizard.resource.sqlite.overSftp');

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border-1 bg-bg-2/60" data-testid="sqlite-source">
      <div className="border-b border-border-1 px-4 py-3">
        <label className="flex flex-col gap-1 text-xs text-fg-2">
          {t('tasks.wizard.resource.sqlite.pathLabel')}
          <input
            className="num rounded-sm border border-border-1 bg-bg-1 px-2.5 py-1.5 text-sm text-fg-1 focus-visible:outline-2 focus-visible:outline-accent"
            value={draft.sqlitePath}
            placeholder={access === 'local' ? '/Users/…/datos.sqlite' : '/var/lib/app/datos.db'}
            spellCheck={false}
            onChange={(e) => dispatch({ type: 'sqlitePath', path: e.target.value })}
            data-testid="sqlite-path"
          />
        </label>
        <p className="mt-1 text-[11px] text-fg-3">{t('tasks.wizard.resource.sqlite.pathHint', { where })}</p>
      </div>
      <div className="grid min-h-0 flex-1 grid-cols-[280px_minmax(0,1fr)]">
        <div className="flex min-h-0 flex-col border-r border-border-1">
          <div className="flex items-center gap-2 border-b border-border-1 px-3 py-2">
            <button
              type="button"
              className="grid size-6 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1 disabled:opacity-40"
              onClick={() => setDir(parentOf(dir))}
              disabled={dir === '/'}
              aria-label={t('tasks.wizard.resource.up')}
            >
              <ArrowUp size={14} aria-hidden />
            </button>
            <span className="num min-w-0 flex-1 truncate text-xs text-fg-2" title={dir}>
              {dir}
            </span>
          </div>
          <ul className="min-h-0 flex-1 overflow-y-auto p-1.5" aria-label={t('tasks.wizard.resource.sqlite.browse')}>
            {listing.isPending && <Skeleton className="m-1 h-24" />}
            {listing.isError && <li className="p-3 text-sm text-err">{t('tasks.wizard.resource.loadError', { message: errorText(t, listing.error) })}</li>}
            {entries.map((e) => (
              <Entry
                key={e.path}
                entry={e}
                chosen={e.path === path}
                locale={locale}
                onOpen={() => setDir(e.path)}
                onPick={() => dispatch({ type: 'sqlitePath', path: e.path })}
              />
            ))}
          </ul>
        </div>
        <div className="flex min-h-0 flex-col">
          {isAbsolutePath(path) && name ? (
            <Tables
              key={path}
              serverId={serverId}
              access={access}
              db={{ name }}
              draft={draft}
              dispatch={dispatch}
              locale={locale}
              sqliteFile={path}
            />
          ) : (
            <p className="p-5 text-sm text-fg-3">{t('tasks.wizard.resource.sqlite.noTables')}</p>
          )}
        </div>
      </div>
      <p className="flex items-start gap-2 border-t border-border-1 bg-bg-1/60 px-4 py-2.5 text-[11px] leading-relaxed text-fg-2">
        <Info size={13} className="mt-0.5 shrink-0 text-info" aria-hidden />
        {t('tasks.wizard.resource.sqlite.consistency')}
      </p>
    </div>
  );
}

function Entry({
  entry,
  chosen,
  locale,
  onOpen,
  onPick,
}: {
  entry: FileEntryDto;
  chosen: boolean;
  locale: string;
  onOpen: () => void;
  onPick: () => void;
}) {
  const { t } = useTranslation();
  const candidate = !entry.isDir && looksLikeSqlite(entry.name);
  const Icon = entry.isDir ? Folder : candidate ? Database : File;
  return (
    <li>
      <button
        type="button"
        onClick={entry.isDir ? onOpen : onPick}
        aria-label={entry.isDir ? t('tasks.wizard.resource.open', { name: entry.name }) : t('tasks.wizard.resource.sqlite.pick', { name: entry.name })}
        aria-current={chosen || undefined}
        className={cx(
          'flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left transition-colors duration-150',
          chosen ? 'bg-hover' : 'hover:bg-hover/60',
          !entry.isDir && !candidate && 'opacity-60',
        )}
        title={candidate ? t('tasks.wizard.resource.sqlite.candidate') : undefined}
      >
        <Icon size={14} className={candidate ? 'text-ok' : 'text-fg-3'} aria-hidden />
        <span className="min-w-0 flex-1 truncate text-sm text-fg-1">{entry.name}</span>
        {!entry.isDir && <span className="num text-[11px] text-fg-3">{formatBytes(entry.sizeBytes, locale)}</span>}
      </button>
    </li>
  );
}
