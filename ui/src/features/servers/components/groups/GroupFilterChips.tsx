/**
 * Group filter of the Tasks and Registro chips (SDD §14.4): multi-select, "Sin grupo"
 * included; nothing selected = every group. Hidden while there are no groups.
 */
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { UNGROUPED } from '@/lib/contracts';
import { useServerGroups } from '@/lib/ipc';
import { GroupDot } from './GroupDot';
import { chipColors } from './chipColors';

export function GroupFilterChips({ value, onChange, className }: { value: readonly string[]; onChange: (next: string[]) => void; className?: string }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const { theme } = useTheme();
  const groups = useServerGroups();
  const list = [...(groups.data ?? [])].sort((a, b) => a.position - b.position);
  if (list.length === 0) return null;
  const options = [...list.map((g) => ({ key: g.id, name: g.name, identity: g.identity })), { key: UNGROUPED, name: t('groups.ungrouped'), identity: null }];
  const toggle = (key: string) => onChange(value.includes(key) ? value.filter((k) => k !== key) : [...value, key]);
  return (
    <div role="group" aria-label={t('groups.tasks.filter')} className={cx('flex flex-wrap items-center gap-1.5', className)}>
      {options.map((o) => {
        const on = value.includes(o.key);
        return (
          <motion.button
            key={o.key}
            type="button"
            layout={!reduced}
            transition={reduced ? reducedPreset : quick}
            aria-pressed={on}
            onClick={() => toggle(o.key)}
            className={cx(
              'flex h-7 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-[background-color,border-color,color] duration-150',
              on ? 'text-fg-1' : 'border-border-2 text-fg-2 hover:bg-hover hover:text-fg-1',
            )}
            style={on ? chipColors(o.identity, theme) : undefined}
          >
            <GroupDot identity={o.identity} size={16} icon />
            {o.name}
          </motion.button>
        );
      })}
    </div>
  );
}
