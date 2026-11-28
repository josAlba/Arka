/**
 * The chips of the notification centre: kind and severity (several), server and group
 * (one). An active chip shows its value and an ✕.
 */
import * as RadixMenu from '@radix-ui/react-dropdown-menu';
import { Check, ChevronDown, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { UNGROUPED } from '@/lib/contracts';
import { ALERT_KINDS, SEVERITIES } from '@/lib/contracts-alerts';
import type { AlertChipFilters } from '../model/filters';
import { useServerGroups, useServers } from '@/lib/ipc';


interface Option {
  value: string;
  label: string;
}

function Chip({
  label,
  value,
  options,
  selected,
  onToggle,
  onClear,
  testId,
}: {
  label: string;
  value: string | null;
  options: Option[];
  selected: string[];
  onToggle: (value: string) => void;
  onClear: () => void;
  testId: string;
}) {
  const { t } = useTranslation('alerts');
  const { reduced } = useMotionPreference();
  const active = value !== null;
  return (
    <span className={cx('inline-flex h-8 items-center rounded-full border text-sm transition-colors', active ? 'border-[var(--info)] bg-tint-info text-fg-1' : 'border-border-1 text-fg-2 hover:border-border-2')}>
      <RadixMenu.Root modal={false}>
        <RadixMenu.Trigger asChild>
          <button type="button" className="inline-flex h-full items-center gap-1.5 pr-2 pl-3" data-testid={testId}>
            <span className="text-fg-3">{label}</span>
            {active && <span className="max-w-40 truncate font-medium">{value}</span>}
            {!active && <ChevronDown size={13} aria-hidden />}
          </button>
        </RadixMenu.Trigger>
        <RadixMenu.Portal>
          <RadixMenu.Content align="start" sideOffset={6} collisionPadding={12} asChild>
            <motion.div
              initial={{ opacity: 0, y: reduced ? 0 : -4 }}
              animate={{ opacity: 1, y: 0 }}
              transition={reduced ? reducedPreset : quick}
              className="z-50 max-h-80 min-w-52 overflow-y-auto rounded-md border border-border-2 bg-bg-1 p-1.5 text-sm shadow-float"
            >
              {options.map((o) => (
                <RadixMenu.CheckboxItem
                  key={o.value}
                  checked={selected.includes(o.value)}
                  onSelect={(e) => {
                    e.preventDefault();
                    onToggle(o.value);
                  }}
                  className="flex h-8 items-center gap-2.5 rounded-sm px-2 text-fg-1 outline-none data-[highlighted]:bg-hover"
                >
                  <span className="grid size-4 place-items-center">{selected.includes(o.value) && <Check size={13} aria-hidden />}</span>
                  {o.label}
                </RadixMenu.CheckboxItem>
              ))}
            </motion.div>
          </RadixMenu.Content>
        </RadixMenu.Portal>
      </RadixMenu.Root>
      {active && (
        <button type="button" aria-label={`${t('view.filters.clear')}: ${label}`} onClick={onClear} className="mr-1.5 grid size-5 place-items-center rounded-full text-fg-3 hover:bg-hover hover:text-fg-1">
          <X size={12} aria-hidden />
        </button>
      )}
    </span>
  );
}

const many = (labels: string[]) => (labels.length === 0 ? null : labels.length === 1 ? (labels[0] ?? null) : `${labels[0] ?? ''} +${labels.length - 1}`);

export function AlertFilters({ value, onChange }: { value: AlertChipFilters; onChange: (next: AlertChipFilters) => void }) {
  const { t } = useTranslation('alerts');
  const servers = useServers().data ?? [];
  const groups = useServerGroups().data ?? [];
  const kindOptions = useMemo(() => ALERT_KINDS.map((k) => ({ value: k, label: t(`kindLabel.${k}`) })), [t]);
  const severityOptions = useMemo(() => SEVERITIES.map((s) => ({ value: s, label: t(`severity.${s}`) })), [t]);
  const serverOptions = servers.map((s) => ({ value: s.id, label: s.name }));
  const groupOptions = groups.length > 0 ? [...[...groups].sort((a, b) => a.position - b.position).map((g) => ({ value: g.id, label: g.name })), { value: UNGROUPED, label: t('view.filters.ungrouped') }] : [];
  const labelOf = (options: Option[], v: string) => options.find((o) => o.value === v)?.label ?? v;
  const toggle = <T extends string>(list: T[], v: T): T[] => (list.includes(v) ? list.filter((x) => x !== v) : [...list, v]);
  return (
    <div className="flex flex-wrap items-center gap-2" role="toolbar" aria-label={t('view.filters.label')}>
      <Chip
        testId="alerts-chip-kind"
        label={t('view.filters.kind')}
        value={many(value.kinds.map((k) => labelOf(kindOptions, k)))}
        options={kindOptions}
        selected={value.kinds}
        onToggle={(v) => {
          const kind = ALERT_KINDS.find((k) => k === v);
          if (kind) onChange({ ...value, kinds: toggle(value.kinds, kind) });
        }}
        onClear={() => onChange({ ...value, kinds: [] })}
      />
      <Chip
        testId="alerts-chip-severity"
        label={t('view.filters.severity')}
        value={many(value.severities.map((s) => labelOf(severityOptions, s)))}
        options={severityOptions}
        selected={value.severities}
        onToggle={(v) => {
          const s = SEVERITIES.find((x) => x === v);
          if (s) onChange({ ...value, severities: toggle(value.severities, s) });
        }}
        onClear={() => onChange({ ...value, severities: [] })}
      />
      {serverOptions.length > 0 && (
        <Chip
          testId="alerts-chip-server"
          label={t('view.filters.server')}
          value={value.serverId ? labelOf(serverOptions, value.serverId) : null}
          options={serverOptions}
          selected={value.serverId ? [value.serverId] : []}
          onToggle={(v) => onChange({ ...value, serverId: value.serverId === v ? null : v })}
          onClear={() => onChange({ ...value, serverId: null })}
        />
      )}
      {groupOptions.length > 0 && (
        <Chip
          testId="alerts-chip-group"
          label={t('view.filters.group')}
          value={value.groupId ? labelOf(groupOptions, value.groupId) : null}
          options={groupOptions}
          selected={value.groupId ? [value.groupId] : []}
          onToggle={(v) => onChange({ ...value, groupId: value.groupId === v ? null : v })}
          onClear={() => onChange({ ...value, groupId: null })}
        />
      )}
    </div>
  );
}
