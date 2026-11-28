/**
 * "Tablas" of a database version: sortable table (rows, data / index / dump bytes, short dump
 * fingerprint) whose rows open the CREATE statement, and the views, routines, triggers and
 * events of the dump.
 */
import { ArrowDown, ArrowUp, ArrowUpDown, Check, ChevronRight, Copy, Database, Eye } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ReportTableDto, VersionReportDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useClipboard } from '../../hooks/useClipboard';
import { asObjectKind, sortTables, type SortDir, type TableSortKey } from '../../model/index-format';
import { EmptyNote, HashChip, SectionTitle } from './bits';

const GRID = 'grid grid-cols-[minmax(200px,1.6fr)_repeat(4,minmax(90px,1fr))_120px] items-center gap-x-4';

const COLUMNS: { key: TableSortKey; label: 'name' | 'rows' | 'data' | 'index' | 'dump' }[] = [
  { key: 'name', label: 'name' },
  { key: 'rows', label: 'rows' },
  { key: 'dataBytes', label: 'data' },
  { key: 'indexBytes', label: 'index' },
  { key: 'dumpBytes', label: 'dump' },
];

export function ReportTables({ report }: { report: VersionReportDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [sort, setSort] = useState<{ key: TableSortKey; dir: SortDir }>({ key: 'dataBytes', dir: 'desc' });
  const [open, setOpen] = useState<string | null>(null);
  const rows = useMemo(() => sortTables(report.tables, sort.key, sort.dir), [report.tables, sort]);
  if (report.summary.kind !== 'database' || report.tables.length === 0) {
    return <EmptyNote icon={<Database size={16} aria-hidden />} body={t('catalog.index.tables.empty')} />;
  }
  const onSort = (key: TableSortKey) =>
    setSort((cur) => (cur.key === key ? { key, dir: cur.dir === 'asc' ? 'desc' : 'asc' } : { key, dir: key === 'name' ? 'asc' : 'desc' }));

  return (
    <div className="flex flex-col gap-6">
      <section aria-label={t('catalog.index.tables.label')}>
        <SectionTitle aside={t('catalog.index.tables.count', { count: report.tables.length })}>{t('catalog.index.report.tabs.tables')}</SectionTitle>
        <div role="table" aria-label={t('catalog.index.tables.label')} className="overflow-hidden rounded-md border border-border-1">
          <div role="row" className={cx(GRID, 'h-9 border-b border-border-1 bg-bg-2 px-3 text-[11px] font-medium text-fg-3')}>
            {COLUMNS.map((c) => {
              const active = sort.key === c.key;
              const Icon = active ? (sort.dir === 'asc' ? ArrowUp : ArrowDown) : ArrowUpDown;
              const label = t(`catalog.index.tables.${c.label}`);
              return (
                <span key={c.key} role="columnheader" aria-sort={active ? (sort.dir === 'asc' ? 'ascending' : 'descending') : 'none'} className={c.key === 'name' ? '' : 'text-right'}>
                  <button
                    type="button"
                    onClick={() => onSort(c.key)}
                    aria-label={t('catalog.index.tables.sortBy', { column: label })}
                    className={cx('inline-flex items-center gap-1 rounded-sm hover:text-fg-1', active && 'text-fg-1')}
                  >
                    {label}
                    <Icon size={11} aria-hidden className={active ? '' : 'opacity-50'} />
                  </button>
                </span>
              );
            })}
            <span role="columnheader">{t('catalog.index.tables.fingerprint')}</span>
          </div>
          {rows.map((table) => (
            <TableRow key={table.name} table={table} open={open === table.name} onToggle={() => setOpen((cur) => (cur === table.name ? null : table.name))} />
          ))}
        </div>
      </section>
      {report.objects.length > 0 && (
        <section aria-label={t('catalog.index.tables.objects')}>
          <SectionTitle aside={formatNumber(report.objects.length, locale)}>{t('catalog.index.tables.objects')}</SectionTitle>
          <ul className="grid grid-cols-2 gap-2">
            {report.objects.map((o) => {
              const kind = asObjectKind(o.kind);
              return (
                <li key={`${o.kind}:${o.name}`} className="flex min-w-0 items-center gap-3 rounded-md border border-border-1 bg-bg-2 px-3 py-2">
                  <span className="w-28 shrink-0 text-[11px] text-fg-3">{kind ? t(`catalog.index.tables.objectKinds.${kind}`) : o.kind}</span>
                  <span className="num min-w-0 flex-1 truncate text-xs text-fg-1">{o.name}</span>
                  {o.definer && (
                    <span className="num hidden truncate text-[11px] text-fg-3 xl:inline" title={`${t('catalog.index.tables.definer')}: ${o.definer}`}>
                      {o.definer}
                    </span>
                  )}
                  <HashChip sha={o.definitionSha256} label={t('catalog.version.copyHash')} />
                </li>
              );
            })}
          </ul>
        </section>
      )}
    </div>
  );
}

function TableRow({ table, open, onToggle }: { table: ReportTableDto; open: boolean; onToggle: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const sql = useClipboard();
  const bytes = (n: number | undefined) => (n === undefined ? '—' : formatBytes(n, locale));
  return (
    <div role="rowgroup" className="border-b border-border-1 last:border-b-0" data-table={table.name}>
      <div role="row" className={cx(GRID, 'min-h-10 px-3 py-1.5 transition-colors duration-150 hover:bg-hover', open && 'bg-hover')}>
        <span role="cell" className="flex min-w-0 items-center gap-1.5">
          <button
            type="button"
            onClick={onToggle}
            aria-expanded={open}
            aria-label={open ? t('catalog.index.tables.hideSql', { table: table.name }) : t('catalog.index.tables.showSql', { table: table.name })}
            className="grid size-6 shrink-0 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1"
          >
            <ChevronRight size={13} aria-hidden className={cx('transition-transform duration-150', open && 'rotate-90')} />
          </button>
          <span className="num truncate text-xs text-fg-1">{table.name}</span>
          {table.kind === 'view' && (
            <span className="inline-flex items-center gap-1 text-[11px] text-fg-3">
              <Eye size={11} aria-hidden />
              {t('catalog.index.tables.view')}
            </span>
          )}
        </span>
        <span role="cell" className="num text-right text-xs text-fg-1">{table.rows === undefined ? '—' : formatNumber(table.rows, locale)}</span>
        <span role="cell" className="num text-right text-xs text-fg-2">{bytes(table.dataBytes)}</span>
        <span role="cell" className="num text-right text-xs text-fg-2">{bytes(table.indexBytes)}</span>
        <span role="cell" className="num text-right text-xs text-fg-2">{bytes(table.dumpBytes)}</span>
        <span role="cell">
          <HashChip sha={table.dumpSha256} label={t('catalog.version.copyHash')} />
        </span>
      </div>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="px-3 pb-3"
          >
            {table.createSql ? (
              <div className="relative rounded-md border border-border-1 bg-bg-0/70">
                <IconButton
                  size="sm"
                  label={sql.copied ? t('common.copied') : t('catalog.index.tables.copySql')}
                  icon={sql.copied ? <Check size={12} className="text-ok" /> : <Copy size={12} />}
                  onClick={() => sql.copy(table.createSql ?? '')}
                  className="absolute top-1.5 right-1.5"
                />
                <pre className="num overflow-x-auto px-3 py-2.5 text-[11.5px] leading-relaxed text-fg-2" data-testid="create-sql">
                  {table.createSql}
                </pre>
                {(table.engine || table.collation) && (
                  <p className="num border-t border-border-1 px-3 py-1.5 text-[11px] text-fg-3">{[table.engine, table.collation].filter(Boolean).join(' · ')}</p>
                )}
              </div>
            ) : (
              <p className="text-xs text-fg-3">{t('catalog.index.tables.noSql')}</p>
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
