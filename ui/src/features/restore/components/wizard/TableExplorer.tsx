/** "Solo algunas" tablas: the tables of the dump (from its manifest) with checkboxes, rows and size. */
import { Search } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Checkbox, Skeleton, TextInput } from '@/design-system/primitives';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useVersionContents } from '@/lib/ipc';

export function TableExplorer({ versionId, selected, onChange }: { versionId: string; selected: readonly string[]; onChange: (tables: string[]) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const q = useVersionContents(versionId);
  const [search, setSearch] = useState('');
  const tables = useMemo(() => [...(q.data?.tables ?? [])].sort((a, b) => (b.bytes ?? 0) - (a.bytes ?? 0)), [q.data]);
  const shown = tables.filter((x) => x.name.toLowerCase().includes(search.trim().toLowerCase()));
  const names = tables.map((x) => x.name);
  const all = names.length > 0 && names.every((n) => selected.includes(n));
  const some = selected.length > 0 && !all;

  if (!q.data) {
    return (
      <div className="flex flex-col gap-1.5" aria-busy>
        {[0, 1, 2, 3].map((i) => (
          <Skeleton key={i} className="h-8" />
        ))}
      </div>
    );
  }
  return (
    <div className="overflow-hidden rounded-md border border-border-1 bg-bg-0/40">
      <div className="flex items-center gap-3 border-b border-border-1 px-3 py-2">
        <Checkbox checked={all ? true : some ? 'mixed' : false} onChange={(on) => onChange(on ? names : [])} label={t('restore.wizard.where.db.allTables')} />
        <span className="num text-xs text-fg-2">{t('restore.wizard.where.db.selectedTables', { selected: selected.length, total: names.length })}</span>
        <TextInput
          className="ml-auto w-48"
          type="search"
          aria-label={t('restore.wizard.where.db.tableSearch')}
          placeholder={t('restore.wizard.where.db.tableSearch')}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          leading={<Search size={13} />}
        />
      </div>
      <ul className="max-h-[232px] overflow-y-auto overscroll-contain py-1" aria-label={t('restore.wizard.where.db.tables')}>
        {shown.map((x) => {
          const on = selected.includes(x.name);
          return (
            <li key={x.name} className="flex h-8 items-center gap-3 px-3 hover:bg-hover">
              <Checkbox checked={on} onChange={(v) => onChange(v ? [...selected, x.name] : selected.filter((n) => n !== x.name))} label={x.name} />
              <span className="num min-w-0 flex-1 truncate text-[12.5px] text-fg-1">{x.name}</span>
              {x.rows !== undefined && <span className="num text-[11px] text-fg-3">{t('restore.wizard.where.db.rows', { rows: formatNumber(x.rows, locale) })}</span>}
              <span className="num w-20 text-right text-[11px] text-fg-2">{x.bytes !== undefined ? formatBytes(x.bytes, locale) : '—'}</span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
