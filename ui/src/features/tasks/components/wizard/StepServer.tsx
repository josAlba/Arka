/** Step 1 — pick the server (or register one on the spot). */
import { Check, Lock, Plus, TriangleAlert } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, spring, stagger } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { AccessChips } from '@/features/schematic/components/AccessChips';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import { useServerEditor } from '@/features/servers/store';
import type { ServerDto } from '@/lib/contracts';
import { formatLatency } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { StepHeader } from './StepHeader';

export function StepServer({
  servers,
  selected,
  locked,
  onSelect,
}: {
  servers: ServerDto[];
  selected: string | null;
  locked: boolean;
  onSelect: (serverId: string) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const openCreate = useServerEditor((s) => s.openCreate);
  const current = servers.find((s) => s.id === selected);

  return (
    <div>
      <StepHeader title={t('tasks.wizard.server.title')} body={t('tasks.wizard.server.body')} />
      {locked && (
        <p className="mb-4 inline-flex items-center gap-2 rounded-sm bg-hover px-3 py-2 text-xs text-fg-2">
          <Lock size={13} aria-hidden />
          {t('tasks.wizard.server.locked')}
        </p>
      )}
      <div role="radiogroup" aria-label={t('tasks.wizard.steps.server')} className="grid grid-cols-[repeat(auto-fill,minmax(250px,1fr))] gap-3">
        {servers.map((s, i) => {
          const active = s.id === selected;
          return (
            <motion.button
              key={s.id}
              type="button"
              role="radio"
              aria-checked={active}
              disabled={locked && !active}
              onClick={() => onSelect(s.id)}
              initial={{ opacity: 0, y: reduced ? 0 : 6 }}
              animate={{ opacity: 1, y: 0 }}
              transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(i, stagger.listMax) * stagger.list }}
              className={cx(
                'relative flex flex-col gap-2.5 rounded-node border bg-bg-2 p-4 text-left shadow-node transition-[border-color,background-color] duration-150 disabled:opacity-40',
                active ? 'border-accent ring-1 ring-accent/40' : 'border-border-1 hover:border-border-2',
              )}
            >
              <span className="flex items-center gap-2">
                <HealthDot health={s.health} label={t(`health.${s.health}`)} />
                <span className="truncate text-md font-semibold text-fg-1">{s.name}</span>
                <span className="num ml-auto text-xs text-fg-3">{s.latencyMs !== undefined ? formatLatency(s.latencyMs, locale) : t(`health.${s.health}`)}</span>
              </span>
              <span className="num truncate text-xs text-fg-3">{s.host}</span>
              <span className="flex items-center justify-between gap-2">
                <AccessChips accesses={s.accesses} />
                <span className="shrink-0 text-xs text-fg-3">
                  {s.planIds.length > 0 ? t('tasks.wizard.server.tasks', { count: s.planIds.length }) : t('tasks.wizard.server.noTasks')}
                </span>
              </span>
              {active && (
                <motion.span
                  aria-hidden
                  initial={{ scale: reduced ? 1 : 0.4, opacity: 0 }}
                  animate={{ scale: 1, opacity: 1 }}
                  transition={reduced ? reducedPreset : spring.snappy}
                  className="absolute -top-2 -right-2 grid size-5 place-items-center rounded-full bg-accent text-accent-fg shadow-node"
                >
                  <Check size={12} strokeWidth={3} />
                </motion.span>
              )}
            </motion.button>
          );
        })}
        {!locked && (
          <button
            type="button"
            onClick={() => openCreate((id) => onSelect(id))}
            className="flex min-h-[112px] items-center gap-3 rounded-node border border-dashed border-border-2 p-4 text-left text-fg-3 transition-colors hover:border-fg-3 hover:bg-hover hover:text-fg-1"
          >
            <span className="grid size-8 place-items-center rounded-full border border-border-2">
              <Plus size={15} aria-hidden />
            </span>
            <span className="flex flex-col">
              <span className="text-sm font-medium">{t('tasks.wizard.server.newServer')}</span>
              <span className="text-xs">{t('tasks.wizard.server.newServerHint')}</span>
            </span>
          </button>
        )}
      </div>
      {servers.length === 0 && <p className="mt-4 text-sm text-fg-3">{t('tasks.wizard.server.empty')}</p>}
      {current?.health === 'offline' && (
        <p className="mt-4 flex items-start gap-2 rounded-sm border border-warn/30 bg-tint-warn px-3 py-2 text-xs leading-relaxed text-fg-1">
          <TriangleAlert size={14} className="mt-px shrink-0 text-warn" aria-hidden />
          {t('tasks.wizard.server.offlineWarning')}
        </p>
      )}
    </div>
  );
}
