/**
 * A line diff (unified): removed lines in the error tint, added ones in the ok tint, the
 * unchanged ones far from a change folded. Used by the save conflict and by "Versiones en
 * las copias". Each line carries a sign (−/+) as well as the colour.
 */
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { diffLines, hunks } from '../model/diff';

export function DiffView({ before, after, beforeLabel, afterLabel }: { before: string; after: string; beforeLabel: string; afterLabel: string }) {
  const { t } = useTranslation('files');
  const result = useMemo(() => diffLines(before, after), [before, after]);
  const rows = useMemo(() => hunks(result.lines), [result.lines]);
  return (
    <div className="flex min-h-0 flex-col gap-2" data-testid="file-diff">
      <div className="flex items-center gap-4 text-xs text-fg-2">
        <span className="flex items-center gap-1.5">
          <span aria-hidden className="num font-semibold text-err">−</span>
          {beforeLabel}
        </span>
        <span className="flex items-center gap-1.5">
          <span aria-hidden className="num font-semibold text-ok">+</span>
          {afterLabel}
        </span>
        <span className="tnum ml-auto">{t('diff.summary', { added: result.added, removed: result.removed })}</span>
      </div>
      {result.truncated ? (
        <p className="rounded-sm bg-hover px-3 py-2 text-sm text-fg-2">{t('diff.tooDifferent', { added: result.added, removed: result.removed })}</p>
      ) : result.added + result.removed === 0 ? (
        <p className="rounded-sm bg-hover px-3 py-2 text-sm text-fg-2">{t('diff.same')}</p>
      ) : (
        <div className="min-h-0 overflow-auto rounded-sm border border-border-1 bg-bg-0 font-mono text-xs leading-relaxed">
          {rows.map((row, i) =>
            row.kind === 'fold' ? (
              <div key={i} className="border-y border-border-1 bg-hover/60 px-3 py-0.5 text-fg-3">
                {t('diff.folded', { count: row.count })}
              </div>
            ) : (
              <div
                key={i}
                className={
                  row.kind === 'add' ? 'flex bg-tint-ok' : row.kind === 'del' ? 'flex bg-tint-err' : 'flex'
                }
              >
                <span className="num w-10 shrink-0 select-none px-2 text-right text-fg-3">{row.a ?? ''}</span>
                <span className="num w-10 shrink-0 select-none px-2 text-right text-fg-3">{row.b ?? ''}</span>
                <span aria-hidden className={row.kind === 'add' ? 'w-4 shrink-0 text-ok' : row.kind === 'del' ? 'w-4 shrink-0 text-err' : 'w-4 shrink-0'}>
                  {row.kind === 'add' ? '+' : row.kind === 'del' ? '−' : ' '}
                </span>
                <span className="sr-only">{row.kind === 'add' ? afterLabel : row.kind === 'del' ? beforeLabel : ''}</span>
                <span className="whitespace-pre-wrap break-all pr-3 text-fg-1">{row.text || ' '}</span>
              </div>
            ),
          )}
        </div>
      )}
    </div>
  );
}
