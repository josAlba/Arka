/**
 * The conversion of an explorer (SDD §14.13): overall progress, the table being converted and
 * a line per table (pending, converting, ready) with its rows. Cancellable; a failure shows
 * why. The progress springs between the samples of `explorer://progress`.
 */
import { CheckCircle2, CircleDashed, Hourglass, LoaderCircle, TriangleAlert, XCircle } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, ProgressRing } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ExplorerProgressDto, ExplorerSessionDto, ExplorerTableState } from '@/lib/contracts-explorer';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCloseExplorer, useOpenExplorer } from '@/lib/ipc-explorer';
import { useExplorerUi } from '../store';
import { progressFraction } from '../model/progress';

export function PreparingView({ session, live }: { session: ExplorerSessionDto; live: ExplorerProgressDto | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const p = live && live.state !== 'ready' ? live : session.progress;
  const state = live?.state ?? session.state;
  const fraction = progressFraction(p);
  const close = useCloseExplorer();
  const reopen = useOpenExplorer();
  const ui = useExplorerUi();

  const cancel = () => {
    ui.closeWindow();
    close.mutate(session.id);
  };
  const retry = () => {
    const id = session.id;
    reopen.mutate(
      {
        versionId: session.version.versionId,
        ...(session.tables.length ? { tables: session.tables.map((x) => x.name) } : {}),
        ...(session.sampleRows !== undefined ? { sampleRows: session.sampleRows } : {}),
        createIndexes: session.createIndexes,
      },
      {
        onSuccess: (next) => {
          close.mutate(id);
          ui.openWindow(next);
        },
      },
    );
  };

  if (state === 'failed' || state === 'cancelled') {
    return (
      <div className="grid h-full place-items-center p-8">
        <div className="flex max-w-md flex-col items-center gap-3 text-center" role="alert">
          {state === 'failed' ? <TriangleAlert size={28} className="text-err" aria-hidden /> : <XCircle size={28} className="text-fg-3" aria-hidden />}
          <h3 className="text-lg font-semibold text-fg-1">{state === 'failed' ? t('explorer.preparing.failed') : t('explorer.preparing.cancelled')}</h3>
          {session.error && <p className="num text-sm break-words text-fg-2">{session.error}</p>}
          <div className="mt-2 flex gap-2">
            <Button variant="ghost" onClick={cancel}>
              {t('common.close')}
            </Button>
            <Button variant="primary" onClick={retry} disabled={reopen.isPending}>
              {t('explorer.preparing.retry')}
            </Button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="grid h-full grid-cols-[minmax(320px,420px)_minmax(0,560px)] place-content-center gap-12 p-10" data-testid="explorer-preparing">
      <div className="flex flex-col items-center justify-center gap-5 text-center">
        <Ring fraction={fraction} />
        <div aria-live="polite">
          <h3 className="text-lg font-semibold text-fg-1">{t('explorer.preparing.title')}</h3>
          <p className="mt-1 text-sm text-fg-2">
            {state === 'queued' ? t('explorer.preparing.queued') : p.currentTable ? t('explorer.preparing.converting', { table: p.currentTable }) : t('explorer.preparing.starting')}
          </p>
          <p className="num mt-2 text-xs text-fg-3">
            {t('explorer.preparing.summary', { done: p.tablesDone, total: p.tablesTotal, rows: formatNumber(p.rowsDone, locale) })}
            {p.bytesTotal ? ` · ${t('explorer.preparing.bytes', { done: formatBytes(p.bytesDone, locale), total: formatBytes(p.bytesTotal, locale) })}` : ''}
          </p>
        </div>
        <Button variant="secondary" onClick={cancel}>
          {t('explorer.preparing.cancel')}
        </Button>
      </div>
      <ul className="flex max-h-[60vh] flex-col gap-1 overflow-y-auto rounded-md border border-border-1 bg-bg-2 p-2" data-testid="preparing-tables">
        {p.tables.map((x) => (
          <TableLine key={x.name} name={x.name} state={x.state} rows={x.rows} expected={x.rowsExpected} reduced={reduced} />
        ))}
      </ul>
    </div>
  );
}

function Ring({ fraction }: { fraction: number }) {
  const { t } = useTranslation();
  return (
    <ProgressRing value={fraction} size={132} stroke={8} label={t('explorer.preparing.title')}>
      <span className="num text-2xl font-semibold text-fg-1">{Math.round(fraction * 100)} %</span>
    </ProgressRing>
  );
}

const ICON: Record<ExplorerTableState, typeof CheckCircle2> = { pending: CircleDashed, converting: LoaderCircle, done: CheckCircle2 };

function TableLine({ name, state, rows, expected, reduced }: { name: string; state: ExplorerTableState; rows: number; expected: number | undefined; reduced: boolean }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const Icon = state === 'pending' && rows === 0 ? (expected === 0 ? Hourglass : ICON.pending) : ICON[state];
  const fraction = state === 'done' ? 1 : expected ? Math.min(1, rows / expected) : 0;
  return (
    <li className={cx('flex items-center gap-3 rounded-sm px-2.5 py-1.5', state === 'converting' && 'bg-hover')} data-table-state={state} data-progress-table={name}>
      <Icon
        size={14}
        aria-label={t(`explorer.preparing.table.${state}`)}
        className={cx('shrink-0', state === 'done' ? 'text-ok' : state === 'converting' ? 'text-info' : 'text-fg-3', state === 'converting' && !reduced && 'animate-spin')}
      />
      <span className={cx('num min-w-0 flex-1 truncate text-[13px]', state === 'pending' ? 'text-fg-3' : 'text-fg-1')}>{name}</span>
      <span className="relative h-1 w-24 overflow-hidden rounded-full bg-hover" aria-hidden>
        <span
          className={cx('absolute inset-0 origin-left rounded-full transition-transform duration-300 ease-out', state === 'done' ? 'bg-ok' : 'bg-info')}
          style={{ transform: `scaleX(${fraction})` }}
        />
      </span>
      <span className="num w-24 text-right text-xs text-fg-2">{formatNumber(rows, locale)}</span>
    </li>
  );
}
