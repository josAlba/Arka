import * as RadixTooltip from '@radix-ui/react-tooltip';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ResourceNodeDto } from '@/lib/contracts';
import { formatDateTime, formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSchematicUi } from '../../store';

/** Hover card of a resource: last copy, next copy and retention (SDD §14.3). */
export function ResourceTooltip({ resource: r, children }: { resource: ResourceNodeDto; children: ReactNode }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  // Hidden while a panel is open or something is being dragged.
  const panelOpen = useSchematicUi((s) => s.selection !== null || s.dragging !== null);
  const rows: [string, string][] = [
    [
      t('schematic.tooltip.last'),
      r.lastRun
        ? `${formatDateTime(r.lastRun.at, locale)} · ${formatDuration(r.lastRun.durationMs, locale)}`
        : t('schematic.tooltip.never'),
    ],
    [t('schematic.tooltip.next'), r.nextRunAt ? formatDateTime(r.nextRunAt, locale) : r.scheduleLabel],
    [
      t('schematic.tooltip.retention'),
      r.versionsMax !== undefined
        ? t('schematic.tooltip.kept', { kept: r.versionsKept, max: r.versionsMax })
        : t('schematic.tooltip.keptNoMax', { kept: r.versionsKept }),
    ],
  ];
  if ((r.damagedVersions ?? 0) > 0) rows.push([t('ops.schematic.verification'), t('ops.schematic.damaged', { count: r.damagedVersions ?? 0 })]);
  return (
    <RadixTooltip.Root delayDuration={650} {...(panelOpen ? { open: false } : {})}>
      <RadixTooltip.Trigger asChild>
        <div>{children}</div>
      </RadixTooltip.Trigger>
      <RadixTooltip.Portal>
        <RadixTooltip.Content side="top" sideOffset={10} collisionPadding={16} asChild>
          <motion.div
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="z-50 w-64 rounded-md border border-border-2 bg-bg-1 p-3 text-xs shadow-float"
          >
            <p className="mb-2 text-fg-2">{r.scheduleLabel}</p>
            <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
              {rows.map(([k, v]) => (
                <div key={k} className="contents">
                  <dt className="text-fg-3">{k}</dt>
                  <dd className="num text-right text-fg-1">{v}</dd>
                </div>
              ))}
            </dl>
          </motion.div>
        </RadixTooltip.Content>
      </RadixTooltip.Portal>
    </RadixTooltip.Root>
  );
}
