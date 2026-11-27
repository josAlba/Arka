/**
 * Filters of the Registro as animated chips (SDD §14.4): each chip opens a
 * checklist; once active it shows its value and an ✕. Plus a debounced search.
 */
import * as RadixMenu from '@radix-ui/react-dropdown-menu';
import { Check, ChevronDown, FileSearch, Search, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { UNGROUPED, type ActivityCategory, type ActivityLevel, type ResourceKind, type VersionStatusFilter } from '@/lib/contracts';
import { useLocale } from '@/lib/hooks';
import { usePlans, useServerGroups, useServers } from '@/lib/ipc';
import { useDebounced } from '../hooks/useDebounced';
import { activeFilterCount, levelSelection, rangeOf, toggle } from '../model/filters';
import { useCatalogUi, type RangeKind } from '../store';

interface Option<T extends string> {
  value: T;
  label: string;
  hint?: string;
}

const KINDS: ResourceKind[] = ['database', 'files'];
const STATUSES: VersionStatusFilter[] = ['available', 'pinned', 'deleted', 'corrupt'];
const CATEGORIES: ActivityCategory[] = ['run', 'retention', 'health', 'config', 'system', 'restore', 'terminal', 'files', 'containers'];
const LEVELS: ActivityLevel[] = ['info', 'warn', 'error'];
const RANGES: Exclude<RangeKind, 'day'>[] = ['today', '7d', '30d'];

export function FilterBar() {
  const { t } = useTranslation();
  const locale = useLocale();
  const tab = useCatalogUi((s) => s.tab);
  const filters = useCatalogUi((s) => s.filters);
  const setFilters = useCatalogUi((s) => s.setFilters);
  const resetFilters = useCatalogUi((s) => s.resetFilters);
  const openFileSearch = useCatalogUi((s) => s.openFileSearch);
  const servers = useServers();
  const plans = usePlans();
  const groups = useServerGroups();
  const groupOptions = useMemo<Option<string>[]>(() => {
    const list = [...(groups.data ?? [])].sort((a, b) => a.position - b.position);
    if (list.length === 0) return [];
    const known = new Set(list.map((g) => g.id));
    const ungrouped = (servers.data ?? []).filter((s) => !known.has(s.groupId ?? '')).length;
    return [
      ...list.map((g) => ({ value: g.id, label: g.name, hint: t('groups.servers', { count: g.serverCount }) })),
      { value: UNGROUPED, label: t('groups.ungrouped'), hint: t('groups.servers', { count: ungrouped }) },
    ];
  }, [groups.data, servers.data, t]);

  const serverOptions = useMemo<Option<string>[]>(
    () => (servers.data ?? []).map((s) => ({ value: s.id, label: s.name, hint: s.host })),
    [servers.data],
  );
  const planOptions = useMemo<Option<string>[]>(() => {
    const list: Option<string>[] = (plans.data ?? [])
      .filter((p) => filters.serverIds.length === 0 || filters.serverIds.includes(p.serverId))
      .map((p) => ({ value: p.id, label: p.name, hint: p.serverName }));
    // A task that no longer exists (deleted) but is filtered keeps a chip.
    for (const id of filters.planIds) if (!list.some((o) => o.value === id)) list.push({ value: id, label: t('catalog.filters.deletedPlan') });
    return list;
  }, [plans.data, filters.serverIds, filters.planIds, t]);

  const rangeLabel = filters.range
    ? filters.range.kind === 'day'
      ? new Intl.DateTimeFormat(locale, { weekday: 'short', day: 'numeric', month: 'short' }).format(Date.parse(filters.range.from))
      : t(`catalog.filters.ranges.${filters.range.kind}`)
    : null;

  const active = activeFilterCount(filters, tab);

  return (
    <div className="flex items-center gap-3 py-3" role="toolbar" aria-label={t('catalog.filters.label')}>
      <motion.div layout className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
        <AnimatePresence mode="popLayout" initial={false}>
          {groupOptions.length > 0 && (
            <MultiChip
              key="group"
              name={t('groups.tasks.filter')}
              options={groupOptions}
              selected={filters.groupIds}
              onChange={(groupIds) => setFilters({ groupIds })}
            />
          )}
          <MultiChip
            key="server"
            name={t('catalog.filters.server')}
            options={serverOptions}
            selected={filters.serverIds}
            onChange={(serverIds) => setFilters({ serverIds })}
          />
          <MultiChip
            key="plan"
            name={t('catalog.filters.plan')}
            options={planOptions}
            selected={filters.planIds}
            onChange={(planIds) => setFilters({ planIds })}
          />
          {tab === 'versions' ? (
            <MultiChip<ResourceKind>
              key="kind"
              name={t('catalog.filters.kind')}
              options={KINDS.map((k) => ({ value: k, label: t(`catalog.filters.kinds.${k}`) }))}
              selected={filters.kinds}
              onChange={(kinds) => setFilters({ kinds })}
            />
          ) : (
            <MultiChip<ActivityCategory>
              key="category"
              name={t('catalog.filters.category')}
              options={CATEGORIES.map((c) => ({ value: c, label: t(`catalog.categories.${c}`) }))}
              selected={filters.categories}
              onChange={(categories) => setFilters({ categories })}
            />
          )}
          {tab === 'versions' ? (
            <MultiChip<VersionStatusFilter>
              key="status"
              name={t('catalog.filters.status')}
              options={STATUSES.map((s) => ({ value: s, label: t(`catalog.filters.statuses.${s}`) }))}
              selected={filters.statuses}
              onChange={(statuses) => setFilters({ statuses })}
            />
          ) : (
            <MultiChip<ActivityLevel>
              key="level"
              name={t('catalog.filters.level')}
              options={LEVELS.map((l) => ({ value: l, label: t(`catalog.levels.${l}`) }))}
              selected={filters.levels}
              onChange={(levels) => setFilters({ levels: levelSelection(filters.levels, levels) })}
              valueLabel={
                filters.levels.length > 1 && filters.levels[0]
                  ? t('catalog.filters.levelAtLeast', { level: t(`catalog.levels.${filters.levels[0]}`) })
                  : undefined
              }
            />
          )}
          <DateChip
            key="date"
            name={t('catalog.filters.date')}
            valueLabel={rangeLabel}
            current={filters.range?.kind ?? null}
            onPick={(kind) => setFilters({ range: kind ? rangeOf(kind, Date.now()) : null })}
            options={RANGES.map((r) => ({ value: r, label: t(`catalog.filters.ranges.${r}`) }))}
          />
          {active > 0 && (
            <ChipMotion key="clear">
              <Button variant="ghost" size="sm" onClick={resetFilters}>
                {t('catalog.filters.clear')}
              </Button>
            </ChipMotion>
          )}
        </AnimatePresence>
      </motion.div>
      {tab === 'versions' && (
        <Button
          size="sm"
          variant="ghost"
          icon={<FileSearch size={13} aria-hidden />}
          onClick={() => {
            // Filtered to one task (or one server): offer to search only there.
            const plan = filters.planIds.length === 1 ? planOptions.find((o) => o.value === filters.planIds[0]) : undefined;
            const server = filters.serverIds.length === 1 ? serverOptions.find((o) => o.value === filters.serverIds[0]) : undefined;
            openFileSearch({
              ...(plan ? { planId: plan.value, planName: plan.label } : {}),
              ...(server ? { serverId: server.value, serverName: server.label } : {}),
            });
          }}
        >
          {t('catalog.index.search.open')}
        </Button>
      )}
      <SearchBox
        value={filters.search}
        onChange={(search) => setFilters({ search })}
        placeholder={tab === 'versions' ? t('catalog.filters.search') : t('catalog.filters.searchActivity')}
      />
    </div>
  );
}

function ChipMotion({ children }: { children: ReactNode }) {
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      layout={!reduced}
      initial={{ opacity: 0, scale: reduced ? 1 : 0.92 }}
      animate={{ opacity: 1, scale: 1 }}
      exit={{ opacity: 0, scale: reduced ? 1 : 0.92 }}
      transition={reduced ? reducedPreset : spring.snappy}
      className="flex"
    >
      {children}
    </motion.div>
  );
}

const CHIP =
  'inline-flex h-7 items-center gap-1.5 rounded-full border text-xs font-medium whitespace-nowrap transition-colors duration-150 outline-offset-2';

function ChipShell({
  name,
  valueLabel,
  onClear,
  children,
}: {
  name: string;
  valueLabel: string | null;
  onClear: () => void;
  children: (trigger: ReactNode) => ReactNode;
}) {
  const { t } = useTranslation();
  const on = valueLabel !== null;
  const trigger = (
    <button
      type="button"
      className={cx(
        CHIP,
        on ? 'border-info/40 bg-tint-info pr-1.5 pl-2.5 text-fg-1' : 'border-dashed border-border-2 px-2.5 text-fg-2 hover:border-fg-3 hover:text-fg-1',
      )}
    >
      <span className={on ? 'text-fg-2' : undefined}>{name}</span>
      {on && <span className="max-w-[180px] truncate text-fg-1">{valueLabel}</span>}
      <ChevronDown size={12} aria-hidden className="text-fg-3" />
    </button>
  );
  return (
    <ChipMotion>
      <div className="flex items-center">
        {children(trigger)}
        <AnimatePresence initial={false}>
          {on && (
            <motion.button
              type="button"
              aria-label={t('catalog.filters.remove', { name })}
              onClick={onClear}
              initial={{ opacity: 0, x: -4 }}
              animate={{ opacity: 1, x: 0 }}
              exit={{ opacity: 0, x: -4 }}
              transition={quick}
              className="-ml-px grid h-7 place-items-center overflow-hidden rounded-r-full border border-l-0 border-info/40 bg-tint-info pr-2 pl-1 text-fg-2 hover:text-fg-1"
            >
              <X size={12} aria-hidden />
            </motion.button>
          )}
        </AnimatePresence>
      </div>
    </ChipMotion>
  );
}

function MultiChip<T extends string>({
  name,
  options,
  selected,
  onChange,
  valueLabel: customLabel,
}: {
  name: string;
  options: Option<T>[];
  selected: T[];
  onChange: (next: T[]) => void;
  /** Overrides "first +N" (e.g. "Aviso o superior"). */
  valueLabel?: string | undefined;
}) {
  const { t } = useTranslation();
  const first = options.find((o) => o.value === selected[0])?.label ?? selected[0] ?? '';
  const valueLabel =
    selected.length === 0 ? null : (customLabel ?? (selected.length === 1 ? first : t('catalog.filters.more', { first, count: selected.length - 1 })));
  return (
    <ChipShell name={name} valueLabel={valueLabel} onClear={() => onChange([])}>
      {(trigger) => (
        <MenuShell trigger={trigger}>
          {options.map((o) => (
            <RadixMenu.CheckboxItem
              key={o.value}
              checked={selected.includes(o.value)}
              onCheckedChange={() => onChange(toggle(selected, o.value))}
              onSelect={(e) => e.preventDefault()}
              className="flex h-8 items-center gap-2 rounded-sm px-2 text-fg-1 outline-none data-[highlighted]:bg-hover"
            >
              <span className="grid size-4 place-items-center rounded-[4px] border border-border-2 data-[state=checked]:border-accent">
                <RadixMenu.ItemIndicator>
                  <Check size={12} className="text-ok" aria-hidden />
                </RadixMenu.ItemIndicator>
              </span>
              <span className="flex-1 truncate">{o.label}</span>
              {o.hint && <span className="num truncate text-[11px] text-fg-3">{o.hint}</span>}
            </RadixMenu.CheckboxItem>
          ))}
        </MenuShell>
      )}
    </ChipShell>
  );
}

function DateChip({
  name,
  valueLabel,
  current,
  options,
  onPick,
}: {
  name: string;
  valueLabel: string | null;
  current: RangeKind | null;
  options: Option<Exclude<RangeKind, 'day'>>[];
  onPick: (kind: Exclude<RangeKind, 'day'> | null) => void;
}) {
  return (
    <ChipShell name={name} valueLabel={valueLabel} onClear={() => onPick(null)}>
      {(trigger) => (
        <MenuShell trigger={trigger}>
          <RadixMenu.RadioGroup value={current ?? ''}>
            {options.map((o) => (
              <RadixMenu.RadioItem
                key={o.value}
                value={o.value}
                onSelect={() => onPick(o.value)}
                className="flex h-8 items-center gap-2 rounded-sm px-2 text-fg-1 outline-none data-[highlighted]:bg-hover"
              >
                <span className="grid size-4 place-items-center">
                  <RadixMenu.ItemIndicator>
                    <Check size={13} className="text-ok" aria-hidden />
                  </RadixMenu.ItemIndicator>
                </span>
                {o.label}
              </RadixMenu.RadioItem>
            ))}
          </RadixMenu.RadioGroup>
        </MenuShell>
      )}
    </ChipShell>
  );
}

function MenuShell({ trigger, children }: { trigger: ReactNode; children: ReactNode }) {
  const { reduced } = useMotionPreference();
  return (
    <RadixMenu.Root modal={false}>
      <RadixMenu.Trigger asChild>{trigger}</RadixMenu.Trigger>
      <RadixMenu.Portal>
        <RadixMenu.Content align="start" sideOffset={6} collisionPadding={12} asChild>
          <motion.div
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="z-50 max-h-80 min-w-56 overflow-y-auto rounded-md border border-border-2 bg-bg-1 p-1.5 text-sm shadow-float"
          >
            {children}
          </motion.div>
        </RadixMenu.Content>
      </RadixMenu.Portal>
    </RadixMenu.Root>
  );
}

/** Search with a short debounce (the store — and the query key — change once typing pauses). */
function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState(value);
  const [seen, setSeen] = useState(value);
  // External resets ("Quitar filtros") flow back into the box.
  if (value !== seen) {
    setSeen(value);
    setDraft(value);
  }
  const debounced = useDebounced(draft);
  useEffect(() => {
    if (debounced !== value) onChange(debounced);
    // onChange is a fresh closure every render; the debounced value is what matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [debounced]);
  return (
    <div className="relative w-80 shrink-0">
      <TextInput
        type="search"
        aria-label={t('common.search')}
        placeholder={placeholder}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        leading={<Search size={14} />}
      />
      {draft && (
        <button
          type="button"
          aria-label={t('common.clear')}
          onClick={() => setDraft('')}
          className="absolute top-1/2 right-2 grid size-5 -translate-y-1/2 place-items-center rounded-full text-fg-3 hover:bg-hover hover:text-fg-1"
        >
          <X size={12} aria-hidden />
        </button>
      )}
    </div>
  );
}
