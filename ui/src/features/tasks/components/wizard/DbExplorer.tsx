/**
 * Database explorer: databases (left) → tables of the focused one (right),
 * with sizes, hierarchical tri-state checkboxes (database = all its tables)
 * and a per-table "structure only" toggle. One database per task.
 */
import { ChevronRight, Database, Info, Layers } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Checkbox, Skeleton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AccessKind, DatabaseEntryDto, TableEntryDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useBrowseSource } from '@/lib/ipc';
import type { DraftAction } from '../../hooks/useWizardDraft';
import type { WizardDraft } from '../../model/draft';
import { dbCheckState, selectedTables, toggleDatabase, toggleTable } from '../../model/selection';
import { databaseLabel } from '@/features/sources/model/sources';

export function DbExplorer({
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
  const dbs = useBrowseSource({ serverId, access });
  const list = dbs.data?.kind === 'databases' ? dbs.data.databases : [];
  const [focusedRaw, setFocused] = useState<string | null>(draft.database);
  const focused = focusedRaw ?? list[0]?.name ?? null;
  const focusedDb = list.find((d) => d.name === focused);

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-border-1 bg-bg-2/60">
      <div className="grid min-h-0 flex-1 grid-cols-[280px_minmax(0,1fr)]">
        <div className="flex min-h-0 flex-col border-r border-border-1">
          <h3 className="border-b border-border-1 px-4 py-2.5 text-sm font-semibold">{t('tasks.wizard.resource.databases')}</h3>
          <ul className="min-h-0 flex-1 overflow-y-auto p-1.5" aria-label={t('tasks.wizard.resource.databases')}>
            {dbs.isPending &&
              Array.from({ length: 3 }, (_, i) => (
                <li key={i}>
                  <Skeleton className="m-1 h-12" />
                </li>
              ))}
            {dbs.isError && <li className="p-3 text-sm text-err">{t('tasks.wizard.resource.loadError', { message: errorText(t, dbs.error) })}</li>}
            {list.map((db) => (
              <DbRow
                key={db.name}
                db={db}
                access={access}
                focused={db.name === focused}
                draft={draft}
                onFocus={() => setFocused(db.name)}
                onCheck={(v) => {
                  setFocused(db.name);
                  dispatch(toggleDatabase(db.name, v));
                }}
                locale={locale}
              />
            ))}
          </ul>
        </div>
        <div className="flex min-h-0 flex-col">
          {focusedDb ? (
            <Tables key={focusedDb.name} serverId={serverId} access={access} db={focusedDb} draft={draft} dispatch={dispatch} locale={locale} />
          ) : (
            <p className="p-5 text-sm text-fg-3">{t('tasks.wizard.resource.chooseDb')}</p>
          )}
        </div>
      </div>
      <SelectionFooter serverId={serverId} access={access} draft={draft} />
    </div>
  );
}

function DbRow({
  db,
  access,
  focused,
  draft,
  onFocus,
  onCheck,
  locale,
}: {
  db: DatabaseEntryDto;
  access: AccessKind;
  focused: boolean;
  draft: WizardDraft;
  onFocus: () => void;
  onCheck: (v: boolean) => void;
  locale: string;
}) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const chosen = draft.database === db.name;
  const label = databaseLabel(access, db.name, ts('mongo.allDatabases'));
  return (
    <li
      className={cx(
        'relative flex items-center gap-2.5 rounded-md px-2.5 py-2 transition-colors duration-150',
        focused ? 'bg-hover' : 'hover:bg-hover/60',
      )}
    >
      <Checkbox checked={dbCheckState(draft, db.name, db.tableCount ?? Number.POSITIVE_INFINITY)} onChange={onCheck} label={t('tasks.wizard.resource.selectDb', { db: db.name })} />
      <button type="button" onClick={onFocus} aria-current={focused || undefined} className="flex min-w-0 flex-1 items-center gap-2.5 text-left">
        <Database size={15} className={chosen ? 'text-ok' : 'text-fg-3'} aria-hidden />
        <span className="min-w-0 flex-1">
          <span className="block truncate text-sm font-semibold text-fg-1">{label}</span>
          <span className="num block text-[11px] text-fg-3">
            {[
              db.tableCount !== undefined ? t('tasks.row.tables', { count: db.tableCount }) : null,
              db.sizeBytes !== undefined ? formatBytes(db.sizeBytes, locale) : null,
            ]
              .filter(Boolean)
              .join(' · ') || '—'}
          </span>
        </span>
        <ChevronRight size={14} className={focused ? 'text-fg-2' : 'text-transparent'} aria-hidden />
      </button>
    </li>
  );
}

export function Tables({
  serverId,
  access,
  db,
  draft,
  dispatch,
  locale,
  sqliteFile,
}: {
  serverId: string;
  access: AccessKind;
  db: DatabaseEntryDto;
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
  locale: string;
  /** The tables of this SQLite file (ADR-007) instead of a database of the server. */
  sqliteFile?: string;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const tables = useBrowseSource(sqliteFile !== undefined ? { serverId, access, sqliteFile } : { serverId, access, path: db.name });
  const list = tables.data?.kind === 'tables' ? tables.data.tables : [];
  const names = list.map((x) => x.name);
  const max = Math.max(1, ...list.map((x) => x.sizeBytes));
  const otherChosen = draft.database !== null && draft.database !== db.name;
  const all = draft.database === db.name && draft.allTables;

  return (
    <AnimatePresence mode="wait" initial={false}>
      <motion.div
        key={db.name}
        initial={{ opacity: 0, x: reduced ? 0 : 12 }}
        animate={{ opacity: 1, x: 0 }}
        transition={reduced ? reducedPreset : smooth}
        className="flex min-h-0 flex-1 flex-col"
      >
        <div className="flex items-center gap-3 border-b border-border-1 px-4 py-2">
          <h3 className="text-sm font-semibold">{t('tasks.wizard.resource.tablesOf', { db: db.name })}</h3>
          <label className="ml-auto flex items-center gap-2 text-xs text-fg-2">
            <Checkbox checked={all} onChange={(v) => dispatch(toggleDatabase(db.name, v))} label={t('tasks.wizard.resource.allTables')} />
            {t('tasks.wizard.resource.allTables')}
          </label>
        </div>
        {otherChosen && (
          <p className="flex items-center gap-2 border-b border-border-1 bg-tint-info px-4 py-2 text-xs text-fg-1">
            <Info size={13} className="shrink-0 text-info" aria-hidden />
            {t('tasks.wizard.resource.oneDbHint')}
          </p>
        )}
        <div className="grid grid-cols-[24px_minmax(0,1fr)_120px_76px_92px_112px] gap-x-3 px-4 pt-2 pb-1 text-[11px] text-fg-3" aria-hidden>
          <span />
          <span>{t('tasks.wizard.resource.tablesHeader')}</span>
          <span />
          <span className="text-right">{t('tasks.wizard.resource.sizeHeader')}</span>
          <span className="text-right">{t('tasks.wizard.resource.rowsHeader')}</span>
          <span className="text-center" title={t('tasks.wizard.resource.structureOnlyHint')}>
            {t('tasks.wizard.resource.structureOnly')}
          </span>
        </div>
        <ul className="min-h-0 flex-1 overflow-y-auto overscroll-contain pb-2" aria-label={t('tasks.wizard.resource.tablesOf', { db: db.name })}>
          {tables.isPending && <Skeleton className="mx-4 my-2 h-40" />}
          {list.map((table) => (
            <TableRow
              key={table.name}
              db={db.name}
              table={table}
              max={max}
              draft={draft}
              names={names}
              dispatch={dispatch}
              locale={locale}
              structure={access !== 'mongo'}
            />
          ))}
        </ul>
      </motion.div>
    </AnimatePresence>
  );
}

function TableRow({
  db,
  table,
  max,
  draft,
  names,
  dispatch,
  locale,
  structure: structureAllowed = true,
}: {
  db: string;
  /** "Solo estructura" applies (SQL dumps; not MongoDB). */
  structure?: boolean;
  table: TableEntryDto;
  max: number;
  draft: WizardDraft;
  names: string[];
  dispatch: (a: DraftAction) => void;
  locale: string;
}) {
  const { t } = useTranslation();
  const included = selectedTables(draft, db, names).has(table.name);
  const structure = included && draft.structureOnly.includes(table.name);
  const rows = table.rows === undefined ? '—' : new Intl.NumberFormat(locale, { notation: 'compact', maximumFractionDigits: 1 }).format(table.rows);
  return (
    <li className="group grid h-9 grid-cols-[24px_minmax(0,1fr)_120px_76px_92px_112px] items-center gap-x-3 px-4 hover:bg-hover">
      <Checkbox
        checked={included}
        onChange={(v) => dispatch(toggleTable(draft, db, table.name, v, names, names.length))}
        label={t('tasks.wizard.resource.selectTable', { table: table.name })}
      />
      <span className={cx('num truncate text-[13px]', included ? 'text-fg-1' : 'text-fg-3 line-through decoration-fg-3/40')}>{table.name}</span>
      <span className="relative h-1.5 overflow-hidden rounded-full bg-hover" aria-hidden>
        <span
          className="motion-css absolute inset-0 origin-left rounded-full transition-[transform,background-color,opacity] duration-300"
          style={{
            transform: `scaleX(${Math.max(0.02, table.sizeBytes / max)})`,
            background: !included ? 'var(--fg-3)' : structure ? 'var(--rule-weekly)' : 'var(--accent)',
            opacity: included ? 0.9 : 0.35,
          }}
        />
      </span>
      <span className="num text-right text-xs text-fg-2">{formatBytes(table.sizeBytes, locale)}</span>
      <span className="num text-right text-xs text-fg-3">{rows}</span>
      <span className="flex justify-center">
        <button
          type="button"
          aria-pressed={structure}
          disabled={!included || !structureAllowed}
          title={t('tasks.wizard.resource.structureOnlyHint')}
          aria-label={t('tasks.wizard.resource.structureToggle', { table: table.name })}
          onClick={() => dispatch({ type: 'structureOnly', table: table.name, on: !structure })}
          className={cx(
            'grid h-6 w-10 place-items-center rounded-full border transition-[background-color,border-color,color,opacity] duration-150 disabled:opacity-0',
            structure
              ? 'border-transparent bg-tint-info text-info'
              : 'border-border-1 text-fg-3 opacity-0 group-hover:opacity-100 hover:text-fg-1 focus-visible:opacity-100',
          )}
        >
          <Layers size={13} aria-hidden />
        </button>
      </span>
    </li>
  );
}

function SelectionFooter({ serverId, access, draft }: { serverId: string; access: AccessKind; draft: WizardDraft }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const tables = useBrowseSource(draft.database ? { serverId, access, path: draft.database } : null);
  const list = tables.data?.kind === 'tables' ? tables.data.tables : [];
  if (!draft.database || list.length === 0) {
    return <div className="border-t border-border-1 px-4 py-3 text-xs text-fg-3">{t('tasks.wizard.resource.chooseDb')}</div>;
  }
  const chosen = selectedTables(draft, draft.database, list.map((x) => x.name));
  const size = list.filter((x) => chosen.has(x.name) && !draft.structureOnly.includes(x.name)).reduce((s, x) => s + x.sizeBytes, 0);
  return (
    <div className="flex items-center justify-between gap-3 border-t border-border-1 bg-bg-1/60 px-4 py-3 text-sm">
      <span className="flex items-center gap-2">
        <Database size={14} className="text-ok" aria-hidden />
        <span className="font-semibold">{draft.database}</span>
        {draft.structureOnly.length > 0 && (
          <span className="ml-2 inline-flex items-center gap-1 rounded-full bg-tint-info px-2 py-0.5 text-[11px] text-info">
            <Layers size={11} aria-hidden />
            {t('tasks.wizard.summary.structureOnly', { count: draft.structureOnly.length })}
          </span>
        )}
      </span>
      <span className="num text-fg-2">
        {draft.allTables
          ? t('tasks.wizard.resource.selectionAll', { total: list.length, size: formatBytes(size, locale) })
          : t('tasks.wizard.resource.selection', { selected: chosen.size, total: list.length, size: formatBytes(size, locale) })}
      </span>
    </div>
  );
}
