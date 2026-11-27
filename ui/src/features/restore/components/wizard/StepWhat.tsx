/**
 * Step 1 — "Qué": the server (its identity, as everywhere) and what to restore as selectable
 * cards: the database, the files or the whole server (every resource at one moment).
 */
import { Check, Database, Folder, Layers, TriangleAlert } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Checkbox, Skeleton } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, spring, stagger } from '@/design-system/motion';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import type { RestoreLaneDto, ServerDto } from '@/lib/contracts';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { IdentityMark } from '@/shell/IdentityMark';
import { StepTitle } from './RestoreStepper';

export function StepWhat({
  servers,
  serverId,
  lanes,
  loadingLanes,
  planIds,
  onServer,
  onPlans,
}: {
  servers: readonly ServerDto[];
  serverId: string | null;
  lanes: readonly RestoreLaneDto[] | undefined;
  loadingLanes: boolean;
  planIds: readonly string[];
  onServer: (serverId: string) => void;
  onPlans: (planIds: string[]) => void;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const withTasks = servers.filter((s) => s.planIds.length > 0);
  const server = servers.find((s) => s.id === serverId);
  const all = lanes?.map((l) => l.planId) ?? [];
  const everything = all.length > 1 && all.every((id) => planIds.includes(id));

  return (
    <div>
      <StepTitle title={t('restore.wizard.what.title')} body={t('restore.wizard.what.body')} />
      <h3 className="mb-2 text-xs font-medium text-fg-2">{t('restore.wizard.what.server')}</h3>
      {withTasks.length === 0 ? (
        <p className="text-sm text-fg-3">{t('restore.wizard.what.noServers')}</p>
      ) : (
        <div role="radiogroup" aria-label={t('restore.wizard.what.server')} className="flex flex-wrap gap-2">
          {withTasks.map((s, i) => {
            const active = s.id === serverId;
            return (
              <motion.button
                key={s.id}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => onServer(s.id)}
                initial={{ opacity: 0, y: reduced ? 0 : 4 }}
                animate={{ opacity: 1, y: 0 }}
                transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(i, stagger.listMax) * stagger.list }}
                className={cx(
                  'flex h-11 items-center gap-2.5 rounded-md border bg-bg-2 pr-3.5 pl-2 text-left transition-[border-color,background-color] duration-150',
                  active ? 'border-accent ring-1 ring-accent/40' : 'border-border-1 hover:border-border-2',
                )}
              >
                <IdentityMark identity={s.identity} accesses={s.accesses} size={26} state={s.health === 'offline' ? 'offline' : undefined} badge />
                <span className="flex flex-col leading-tight">
                  <span className="text-sm font-semibold text-fg-1">{s.name}</span>
                  <span className="num flex items-center gap-1.5 text-[11px] text-fg-3">
                    <HealthDot health={s.health} label={t(`health.${s.health}`)} />
                    {s.host}
                  </span>
                </span>
              </motion.button>
            );
          })}
        </div>
      )}

      {server?.health === 'offline' && (
        <p className="mt-3 flex items-start gap-2 rounded-sm border border-warn/30 bg-tint-warn px-3 py-2 text-xs leading-relaxed text-fg-1">
          <TriangleAlert size={14} className="mt-px shrink-0 text-warn" aria-hidden />
          {t('restore.wizard.what.offline', { name: server.name })}
        </p>
      )}

      {serverId && (
        <div className="mt-7">
          {loadingLanes && !lanes ? (
            <div className="grid grid-cols-3 gap-3" aria-busy aria-label={t('restore.wizard.loading')}>
              <Skeleton className="h-[148px]" />
              <Skeleton className="h-[148px]" />
              <Skeleton className="h-[148px]" />
            </div>
          ) : lanes && lanes.length === 0 ? (
            <p className="text-sm text-fg-3">{t('restore.wizard.what.noLanes')}</p>
          ) : lanes && server ? (
            <div role="radiogroup" aria-label={t('restore.wizard.steps.what')} className="grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3">
              {lanes.map((lane, i) => (
                <LaneCard
                  key={lane.planId}
                  lane={lane}
                  index={i}
                  hue={server.identity.hue}
                  only={planIds.length === 1 && planIds[0] === lane.planId}
                  included={planIds.includes(lane.planId)}
                  multi={lanes.length > 1}
                  onOnly={() => onPlans([lane.planId])}
                  onToggle={(on) => onPlans(on ? [...planIds, lane.planId] : planIds.filter((id) => id !== lane.planId))}
                />
              ))}
              {lanes.length > 1 && (
                <ChoiceCard
                  index={lanes.length}
                  hue={server.identity.hue}
                  active={everything}
                  onSelect={() => onPlans(all)}
                  icon={<Layers size={19} aria-hidden />}
                  title={t('restore.wizard.what.both')}
                  subtitle={t('restore.wizard.what.bothHint')}
                  meta={lanes.map((l) => l.title).join(' + ')}
                />
              )}
            </div>
          ) : null}
        </div>
      )}
    </div>
  );
}

function LaneCard({
  lane,
  index,
  hue,
  only,
  included,
  multi,
  onOnly,
  onToggle,
}: {
  lane: RestoreLaneDto;
  index: number;
  hue: number;
  only: boolean;
  included: boolean;
  multi: boolean;
  onOnly: () => void;
  onToggle: (on: boolean) => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const latest = [...lane.versions].reverse().find((v) => v.restorable);
  const db = lane.kind === 'database';
  return (
    <ChoiceCard
      index={index}
      hue={hue}
      active={only}
      partial={!only && included}
      onSelect={onOnly}
      icon={db ? <Database size={19} aria-hidden /> : <Folder size={19} aria-hidden />}
      title={db ? t('restore.wizard.what.database') : t('restore.wizard.what.files')}
      subtitle={lane.title}
      mono={!db}
      meta={
        latest
          ? `${t('restore.wizard.what.versions', { count: lane.versions.filter((v) => v.restorable).length })} · ${t('restore.wizard.what.latest', { when: formatRelative(latest.createdAt, now, locale) })}`
          : t('restore.wizard.what.noVersions')
      }
      check={multi ? <Checkbox checked={included} onChange={onToggle} label={lane.title} /> : undefined}
    />
  );
}

function ChoiceCard({
  index,
  hue,
  active,
  partial = false,
  onSelect,
  icon,
  title,
  subtitle,
  mono = false,
  meta,
  check,
}: {
  index: number;
  hue: number;
  active: boolean;
  partial?: boolean;
  onSelect: () => void;
  icon: ReactNode;
  title: string;
  subtitle: string;
  mono?: boolean;
  meta: string;
  check?: ReactNode;
}) {
  const { reduced } = useMotionPreference();
  const tones = useIdentityTones(hue);
  return (
    <motion.div
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className="relative"
    >
      <button
        type="button"
        role="radio"
        aria-checked={active}
        onClick={onSelect}
        className={cx(
          'flex h-full min-h-[148px] w-full flex-col gap-3 rounded-node border bg-bg-2 p-4 text-left shadow-node transition-[border-color,box-shadow] duration-150',
          active ? 'border-transparent' : partial ? 'border-border-2' : 'border-border-1 hover:border-border-2',
        )}
        style={active ? { boxShadow: `0 0 0 1.5px ${tones.base}, 0 0 28px -8px ${tones.halo}, var(--shadow-node)` } : undefined}
      >
        <span className="grid size-10 place-items-center rounded-full" style={{ background: tones.tint, color: tones.base, boxShadow: `inset 0 0 0 1px ${tones.halo}` }}>
          {icon}
        </span>
        <span className="flex min-w-0 flex-col gap-0.5">
          <span className="text-md font-semibold text-fg-1">{title}</span>
          <span className={cx('truncate text-sm text-fg-2', mono && 'num text-[13px]')}>{subtitle}</span>
        </span>
        <span className="mt-auto text-xs text-fg-3">{meta}</span>
      </button>
      {check && <span className="absolute top-4 right-4">{check}</span>}
      {active && !check && (
        <motion.span
          aria-hidden
          initial={{ scale: reduced ? 1 : 0.4, opacity: 0 }}
          animate={{ scale: 1, opacity: 1 }}
          transition={reduced ? reducedPreset : spring.snappy}
          className="absolute -top-2 -right-2 grid size-5 place-items-center rounded-full shadow-node"
          style={{ background: tones.base, color: tones.ink }}
        >
          <Check size={12} strokeWidth={3} />
        </motion.span>
      )}
    </motion.div>
  );
}
