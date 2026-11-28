/** The tables of an explorer (left column): rows, size, a bar of relative size and a search. */
import { Search, Table2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { TextInput, Tooltip } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import type { ExplorerSessionDto } from '@/lib/contracts-explorer';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';

export function TableList({ session, selected, onSelect }: { session: ExplorerSessionDto; selected: string | null; onSelect: (name: string) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [query, setQuery] = useState('');
  const shown = useMemo(() => session.tables.filter((x) => x.name.toLowerCase().includes(query.trim().toLowerCase())), [session.tables, query]);
  const max = Math.max(1, ...session.tables.map((x) => x.rows));
  return (
    <aside className="flex min-h-0 flex-col border-r border-border-1 bg-bg-0/40" aria-label={t('explorer.window.tablesHeading')}>
      <div className="flex flex-col gap-2 px-3 pt-3 pb-2">
        <h3 className="flex items-center justify-between text-xs font-medium text-fg-2">
          {t('explorer.window.tablesHeading')}
          <span className="num text-fg-3">{session.tables.length}</span>
        </h3>
        <TextInput
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t('explorer.window.tablesSearch')}
          aria-label={t('explorer.window.tablesSearch')}
          leading={<Search size={13} />}
        />
      </div>
      <ul className="min-h-0 flex-1 overflow-y-auto px-1.5 pb-3" data-testid="explorer-tables">
        {shown.length === 0 && <li className="px-3 py-6 text-center text-xs text-fg-3">{t('explorer.window.tablesEmpty')}</li>}
        {shown.map((x) => {
          const active = x.name === selected;
          return (
            <li key={x.name}>
              <button
                type="button"
                onClick={() => onSelect(x.name)}
                aria-current={active ? 'true' : undefined}
                data-explorer-table={x.name}
                className={cx(
                  'group relative flex w-full flex-col gap-1 rounded-sm px-2.5 py-2 text-left transition-colors duration-150',
                  active ? 'bg-hover' : 'hover:bg-hover/60',
                )}
              >
                {active && <span className="absolute inset-y-1.5 left-0 w-[2px] rounded-full bg-accent" aria-hidden />}
                <span className="flex items-center gap-2">
                  <Table2 size={13} className={cx('shrink-0', active ? 'text-accent' : 'text-fg-3')} aria-hidden />
                  <span className={cx('num min-w-0 flex-1 truncate text-[13px]', active ? 'text-fg-1' : 'text-fg-2 group-hover:text-fg-1')}>{x.name}</span>
                  {x.sampled && (
                    <Tooltip content={t('explorer.window.sampledHint')}>
                      <span className="rounded-full bg-tint-info px-1.5 text-[10px] font-medium text-info">{t('explorer.window.sampled')}</span>
                    </Tooltip>
                  )}
                </span>
                <span className="flex items-center gap-2 pl-5">
                  <span className="relative h-1 flex-1 overflow-hidden rounded-full bg-hover" aria-hidden>
                    <span className="absolute inset-0 origin-left rounded-full bg-fg-3/40" style={{ transform: `scaleX(${Math.max(0.02, x.rows / max)})` }} />
                  </span>
                  <span className="num text-[11px] text-fg-3">{t('explorer.window.tableRows', { rows: formatNumber(x.rows, locale) })}</span>
                  {x.bytes !== undefined && <span className="num text-[11px] text-fg-3">· {formatBytes(x.bytes, locale)}</span>}
                </span>
              </button>
            </li>
          );
        })}
      </ul>
    </aside>
  );
}
