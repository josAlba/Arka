/**
 * Tab "SQL" (SDD §14.13): several query tabs, CodeMirror with the SQLite dialect and
 * autocompletion of tables and columns, ⌘⏎ to run, "Detener", the history, the result in the
 * same virtual sheet (with the inspector) and the export to CSV or JSON. A statement that
 * tries to write gets a clear answer: the copy is read-only.
 */
import { Download, History, Lock, Play, Plus, RotateCcw, Square, TimerOff, TriangleAlert, X } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Menu } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import { restoreVersion } from '@/features/restore/entry';
import type { ExplorerQueryResultDto, ExplorerSessionDto, ExplorerTableDto, ExportFormat } from '@/lib/contracts-explorer';
import { errorText } from '@/lib/errors';
import { formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCloseExplorer, useExportExplorerResult, useRunExplorerQuery, useStopExplorerQuery } from '@/lib/ipc-explorer';
import { useToasts } from '@/shell/toasts';
import { downloadText } from '@/features/catalog/hooks/useDownload';
import { addTab, closeTab, initialTabs, newId, patchTab, remember, useSqlTabs, type SqlTabsState } from '../model/sqlTabs';
import { useExplorerUi } from '../store';
import { resultColumns } from '../model/results';
import { CellInspector } from './CellInspector';
import { Grid, type CellPosition, type GridColumn } from './Grid';
import { SqlEditor } from './SqlEditor';

const quoteIdent = (name: string) => `"${name.replace(/"/g, '""')}"`;

export function SqlTab({ session, table }: { session: ExplorerSessionDto; table: ExplorerTableDto | undefined }) {
  const { t } = useTranslation();
  const seed = table ? `SELECT *\nFROM ${quoteIdent(table.name)}\nLIMIT 100;` : '';
  const state = useSqlTabs((s) => s.byExplorer[session.id]);
  useEffect(() => {
    if (!useSqlTabs.getState().byExplorer[session.id]) useSqlTabs.getState().update(session.id, () => initialTabs(seed));
  }, [session.id, seed]);
  const update = useCallback((fn: (s: SqlTabsState) => SqlTabsState) => useSqlTabs.getState().update(session.id, fn), [session.id]);
  const active = state?.tabs.find((x) => x.id === state.active) ?? state?.tabs[0];
  const run = useRunExplorerQuery();
  const stop = useStopExplorerQuery();
  const exporter = useExportExplorerResult();
  const toast = useToasts((s) => s.push);
  const schema = useMemo(() => Object.fromEntries(session.tables.map((x) => [x.name, x.columns.map((c) => c.name)])), [session.tables]);

  const execute = useCallback(() => {
    if (!active || active.running || !active.sql.trim()) return;
    const queryId = newId('q');
    const tabId = active.id;
    const sqlText = active.sql;
    update((s) => ({ ...patchTab(s, tabId, { running: queryId }), history: remember(s.history, sqlText) }));
    run.mutate(
      { explorerId: session.id, queryId, sql: sqlText },
      {
        onSuccess: (result) => update((s) => patchTab(s, tabId, { result, running: undefined })),
        onError: (e) => {
          update((s) => patchTab(s, tabId, { running: undefined }));
          toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });
        },
      },
    );
  }, [active, run, session.id, t, toast, update]);

  const exportAs = (format: ExportFormat) => {
    if (!active?.sql.trim()) return;
    exporter.mutate(
      { explorerId: session.id, queryId: newId('x'), sql: active.sql, format },
      {
        onSuccess: (file) => {
          if (file.status !== 'ok') {
            toast({ tone: file.status === 'readOnly' ? 'warn' : 'err', text: file.status === 'readOnly' ? t('explorer.sql.readOnly') : (file.message ?? t('explorer.sql.errorTitle')) });
            return;
          }
          downloadText(file.fileName, file.content, `${file.mime};charset=utf-8`);
          toast({ tone: 'ok', text: t('explorer.sql.exported', { file: file.fileName, rows: formatNumber(file.rows, 'es') }) });
        },
        onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
      },
    );
  };

  if (!state || !active) return null;
  return (
    <div className="flex h-full flex-col">
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-border-1 px-3">
        <div role="tablist" aria-label={t('explorer.sql.tabsLabel')} className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
          {state.tabs.map((x) => {
            const on = x.id === active.id;
            return (
              <span key={x.id} className={cx('group inline-flex h-7 shrink-0 items-center rounded-sm border pl-2.5 text-xs', on ? 'border-border-2 bg-bg-2 text-fg-1' : 'border-transparent text-fg-3 hover:bg-hover hover:text-fg-1')}>
                <button type="button" role="tab" aria-selected={on} onClick={() => update((s) => ({ ...s, active: x.id }))} className="inline-flex items-center gap-1.5">
                  {x.running && <span className="size-1.5 rounded-full bg-info" aria-hidden />}
                  {t('explorer.sql.tabName', { n: x.n })}
                </button>
                <button type="button" aria-label={t('explorer.sql.closeTab')} onClick={() => update((s) => closeTab(s, x.id))} className="ml-1 grid size-6 place-items-center rounded-sm opacity-0 group-hover:opacity-100 hover:bg-hover focus-visible:opacity-100">
                  <X size={11} aria-hidden />
                </button>
              </span>
            );
          })}
          <button type="button" aria-label={t('explorer.sql.newTab')} onClick={() => update((s) => addTab(s, seed))} className="grid size-7 shrink-0 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1">
            <Plus size={14} aria-hidden />
          </button>
        </div>
        <Menu
          trigger={
            <Button size="sm" variant="ghost" icon={<History size={13} aria-hidden />}>
              {t('explorer.sql.history')}
            </Button>
          }
          items={
            state.history.length
              ? state.history.slice(0, 15).map((h, i) => ({ key: `h${i}`, label: h.replace(/\s+/g, ' ').slice(0, 80), onSelect: () => update((s) => patchTab(s, active.id, { sql: h })) }))
              : [{ key: 'none', label: t('explorer.sql.historyEmpty'), onSelect: () => undefined, disabled: true }]
          }
        />
        <Menu
          trigger={
            <Button size="sm" variant="ghost" icon={<Download size={13} aria-hidden />} disabled={exporter.isPending || !active.sql.trim()}>
              {t('explorer.sql.export')}
            </Button>
          }
          items={[
            { key: 'csv', label: t('explorer.sql.exportCsv'), onSelect: () => exportAs('csv') },
            { key: 'json', label: t('explorer.sql.exportJson'), onSelect: () => exportAs('json') },
          ]}
        />
        {active.running ? (
          <Button size="sm" variant="danger" icon={<Square size={11} aria-hidden fill="currentColor" />} onClick={() => active.running && stop.mutate({ explorerId: session.id, queryId: active.running })}>
            {t('explorer.sql.stop')}
          </Button>
        ) : (
          <Button size="sm" variant="primary" icon={<Play size={12} aria-hidden fill="currentColor" />} onClick={execute} disabled={!active.sql.trim()}>
            {t('explorer.sql.run')}
            <span className="num ml-1 rounded-[4px] border border-accent-fg/25 px-1 text-[10px] text-accent-fg/80">{t('explorer.sql.runHint')}</span>
          </Button>
        )}
      </div>
      <div className="h-[38%] min-h-32 shrink-0 border-b border-border-1 bg-bg-0/30">
        <SqlEditor
          key={active.id}
          value={active.sql}
          onChange={(sqlText) => update((s) => patchTab(s, active.id, { sql: sqlText }))}
          onRun={execute}
          schema={schema}
          label={t('explorer.sql.editorLabel')}
          placeholder={t('explorer.sql.placeholder')}
        />
      </div>
      <div className="min-h-0 flex-1">
        <Result session={session} result={active.result} running={active.running !== undefined} />
      </div>
    </div>
  );
}

function Result({ session, result, running }: { session: ExplorerSessionDto; result: ExplorerQueryResultDto | undefined; running: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [selected, setSelected] = useState<CellPosition | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const close = useCloseExplorer();
  const columns = useMemo<GridColumn[]>(() => (result ? resultColumns(result) : []), [result]);
  if (running) return <p className="p-6 text-sm text-fg-3" aria-busy>{t('explorer.sql.running')}</p>;
  if (!result) return <p className="grid h-full place-items-center px-8 text-center text-sm text-fg-3">{t('explorer.sql.empty')}</p>;
  if (result.status === 'readOnly') {
    return (
      <div className="p-6">
        <div role="alert" className="flex max-w-2xl items-start gap-3 rounded-md border border-info/35 bg-tint-info px-4 py-3.5" data-testid="sql-readonly">
          <Lock size={18} className="mt-0.5 shrink-0 text-info" aria-hidden />
          <div className="flex-1">
            <p className="text-sm font-semibold text-fg-1">{t('explorer.sql.readOnlyTitle')}</p>
            <p className="mt-0.5 text-sm text-fg-2">{t('explorer.sql.readOnly')}</p>
            {result.message && <p className="num mt-2 text-[11px] text-fg-3">{result.message}</p>}
          </div>
          <Button
            size="sm"
            icon={<RotateCcw size={13} aria-hidden />}
            onClick={() => {
              const v = session.version;
              useExplorerUi.getState().closeWindow();
              close.mutate(session.id);
              restoreVersion({ id: v.versionId, serverId: v.serverId, createdAt: v.createdAt });
            }}
          >
            {t('explorer.sql.restore')}
          </Button>
        </div>
      </div>
    );
  }
  if (result.status !== 'ok') {
    const Icon = result.status === 'timeout' ? TimerOff : result.status === 'stopped' ? Square : TriangleAlert;
    const text =
      result.status === 'timeout' ? t('explorer.sql.timeout', { seconds: Math.round(session.limits.timeoutMs / 1000) }) : result.status === 'stopped' ? t('explorer.sql.stopped') : t('explorer.sql.errorTitle');
    return (
      <div className="p-6">
        <div role="alert" className={cx('flex max-w-2xl items-start gap-3 rounded-md border px-4 py-3', result.status === 'error' ? 'border-err/35 bg-tint-err' : 'border-border-2 bg-hover')} data-testid="sql-error">
          <Icon size={16} className={cx('mt-0.5 shrink-0', result.status === 'error' ? 'text-err' : 'text-fg-2')} aria-hidden />
          <div>
            <p className="text-sm font-medium text-fg-1">{text}</p>
            {result.message && <p className="num mt-1 text-xs break-words text-fg-2">{result.message}</p>}
          </div>
        </div>
      </div>
    );
  }
  const cell = selected ? result.rows[selected.row]?.cells[selected.col] : undefined;
  const column = selected ? result.columns[selected.col] : undefined;
  return (
    <div className="flex h-full flex-col">
      <div className="flex min-h-0 flex-1">
        <div className="min-w-0 flex-1">
          {result.rows.length === 0 ? (
            <p className="grid h-full place-items-center text-sm text-fg-3">{t('explorer.sql.noRows')}</p>
          ) : (
            <Grid
              label={t('explorer.sql.tabsLabel')}
              columns={columns}
              rowCount={result.rows.length}
              row={(i) => result.rows[i]}
              selected={selected}
              onSelect={setSelected}
              onOpen={(p) => {
                setSelected(p);
                setInspecting(true);
              }}
            />
          )}
        </div>
        {inspecting && selected && column && (
          <CellInspector explorerId={session.id} column={{ name: column.name, ...(column.kind ? { kind: column.kind } : {}) }} row={result.rows[selected.row]} rowNumber={selected.row + 1} cell={cell} onClose={() => setInspecting(false)} />
        )}
      </div>
      <footer className="flex h-8 shrink-0 items-center gap-3 border-t border-border-1 px-4 text-xs text-fg-3" data-testid="sql-status">
        <span className="num">{t('explorer.sql.result', { rows: formatNumber(result.rows.length, locale), ms: formatNumber(result.elapsedMs, locale) })}</span>
        {result.truncated && <span className="text-warn">{t('explorer.sql.truncated', { rows: formatNumber(result.maxRows, locale) })}</span>}
      </footer>
    </div>
  );
}
