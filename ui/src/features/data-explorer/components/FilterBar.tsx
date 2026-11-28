/**
 * The bar of filters of the sheet: one chip per condition (column · condition · value),
 * combined with AND. Values apply as you type (debounced), conditions fit the column kind.
 */
import { Filter, Plus, X } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import type { ExplorerFilterDto, ExplorerFilterOp, ExplorerTableDto } from '@/lib/contracts-explorer';
import { needsValue, opsFor } from '../model/filters';
import { KindIcon } from './Grid';

const SELECT = 'h-7 rounded-sm border-0 bg-transparent px-1.5 text-xs text-fg-1 outline-none hover:bg-hover focus-visible:ring-2 focus-visible:ring-info/30';

export function FilterBar({
  table,
  filters,
  onChange,
  onAdd,
  focus,
  onFocused,
}: {
  table: ExplorerTableDto;
  filters: ExplorerFilterDto[];
  onChange: (filters: ExplorerFilterDto[]) => void;
  onAdd: (column: string) => void;
  /** Index of a filter whose value should take the focus (just added). */
  focus: number | null;
  onFocused: () => void;
}) {
  const { t } = useTranslation();
  const set = (i: number, patch: Partial<ExplorerFilterDto>) => onChange(filters.map((f, j) => (j === i ? { ...f, ...patch } : f)));
  const first = table.columns.find((c) => !c.primaryKey) ?? table.columns[0];
  return (
    <div role="toolbar" aria-label={t('explorer.filters.label')} className="flex min-h-11 shrink-0 flex-wrap items-center gap-2 border-b border-border-1 px-3 py-1.5" data-testid="filter-bar">
      <Filter size={13} className="text-fg-3" aria-hidden />
      {filters.map((f, i) => (
        <FilterChip
          key={i}
          table={table}
          filter={f}
          autoFocus={focus === i}
          onFocused={onFocused}
          onChange={(patch) => set(i, patch)}
          onRemove={() => onChange(filters.filter((_, j) => j !== i))}
        />
      ))}
      {first && (
        <Button size="sm" variant="ghost" icon={<Plus size={13} aria-hidden />} onClick={() => onAdd(first.name)}>
          {t('explorer.filters.add')}
        </Button>
      )}
      {filters.length > 0 && (
        <Button size="sm" variant="ghost" className="ml-auto" onClick={() => onChange([])}>
          {t('explorer.filters.clear')}
        </Button>
      )}
    </div>
  );
}

function FilterChip({
  table,
  filter,
  autoFocus,
  onFocused,
  onChange,
  onRemove,
}: {
  table: ExplorerTableDto;
  filter: ExplorerFilterDto;
  autoFocus: boolean;
  onFocused: () => void;
  onChange: (patch: Partial<ExplorerFilterDto>) => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const column = table.columns.find((c) => c.name === filter.column);
  const ops = opsFor(column?.kind);
  const [draft, setDraft] = useState(filter.value ?? '');
  const input = useRef<HTMLInputElement>(null);
  const latest = useRef(onChange);
  useEffect(() => {
    latest.current = onChange;
  }, [onChange]);
  useEffect(() => {
    if (draft === (filter.value ?? '')) return;
    const id = setTimeout(() => latest.current({ value: draft }), 320);
    return () => clearTimeout(id);
  }, [draft, filter.value]);
  useEffect(() => {
    if (autoFocus) {
      input.current?.focus();
      onFocused();
    }
  }, [autoFocus, onFocused]);

  return (
    <span className={cx('inline-flex h-8 items-center gap-0.5 rounded-md border bg-bg-2 pr-0.5 pl-1.5', needsValue(filter.op) && !draft.trim() ? 'border-border-2 border-dashed' : 'border-info/40')} data-filter={filter.column}>
      <KindIcon kind={column?.kind} className="text-fg-3" />
      <select
        aria-label={t('explorer.filters.column')}
        className={cx(SELECT, 'num max-w-40')}
        value={filter.column}
        onChange={(e) => {
          const next = table.columns.find((c) => c.name === e.target.value);
          const nextOps = opsFor(next?.kind);
          onChange({ column: e.target.value, op: nextOps.includes(filter.op) ? filter.op : (nextOps[0] ?? 'contains') });
        }}
      >
        {table.columns.map((c) => (
          <option key={c.name} value={c.name}>
            {c.name}
          </option>
        ))}
      </select>
      <select aria-label={t('explorer.filters.operator')} className={cx(SELECT, 'text-fg-2')} value={filter.op} onChange={(e) => onChange({ op: ops.find((o) => o === e.target.value) ?? filter.op })}>
        {ops.map((op: ExplorerFilterOp) => (
          <option key={op} value={op}>
            {t(`explorer.filters.ops.${op}`)}
          </option>
        ))}
      </select>
      {needsValue(filter.op) && (
        <input
          ref={input}
          aria-label={t('explorer.filters.value')}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') onChange({ value: draft });
          }}
          placeholder={t('explorer.filters.value')}
          className="num h-7 w-32 rounded-sm bg-bg-0/60 px-2 text-xs text-fg-1 outline-none placeholder:text-fg-3 focus-visible:ring-2 focus-visible:ring-info/30"
        />
      )}
      <button type="button" aria-label={t('explorer.filters.remove')} onClick={onRemove} className="grid size-6 place-items-center rounded-sm text-fg-3 hover:bg-hover hover:text-fg-1">
        <X size={12} aria-hidden />
      </button>
    </span>
  );
}
