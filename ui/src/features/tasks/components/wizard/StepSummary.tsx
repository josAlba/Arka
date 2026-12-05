/**
 * Step 6 — summary: a mini-schematic server → resource → this Mac (the same
 * pieces as the main schematic: health dot, access chips, Mac silhouette) whose
 * lines draw in and carry a few particles, then every choice with a jump back.
 */
import type { DestinationDto } from '@/lib/contracts-destinations';
import { targetsSummary } from '@/features/destinations/model/destinations';
import { CalendarClock, Database, Folder, PencilLine } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { draw, reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { AccessChips } from '@/features/schematic/components/AccessChips';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import { MacSilhouette } from '@/features/schematic/components/MacSilhouette';
import type { AccessKind, LocalNodeDto, ServerDto } from '@/lib/contracts';
import { formatBytes, formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSchedulePreview } from '@/lib/ipc';
import { useStepTitleFocus } from '@/design-system/useStepTitleFocus';
import { describeRetention } from '@/lib/retention-format';
import { describeSchedule, draftToSchedule } from '@/lib/schedule';
import { canEditSelection, draftAccess, type StepId, type WizardDraft } from '../../model/draft';
import { supportsIncremental } from '@/features/incremental/model';
import '../../tasks.css';

export function StepSummary({
  draft,
  server,
  local,
  editing,
  sourceBytes,
  fileCount,
  onEdit,
  destinations = [],
}: {
  draft: WizardDraft;
  server: ServerDto | undefined;
  local: LocalNodeDto | undefined;
  editing: boolean;
  sourceBytes: number | undefined;
  fileCount: number | undefined;
  onEdit: (step: StepId) => void;
  /** Names of the destinations (the "Destinos" row). */
  destinations?: readonly DestinationDto[];
}) {
  const { t, i18n } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const { t: ti } = useTranslation('incremental');
  const titleRef = useStepTitleFocus();
  const where = targetsSummary(draft.targets, destinations);
  const locale = useLocale();
  const schedule = draftToSchedule(draft.schedule);
  const next = useSchedulePreview(draft.enabled ? schedule : null);
  const access = server ? draftAccess(draft, server.accesses) : null;
  const title = draft.kind === 'database' ? (draft.database ?? '') : (draft.dockerVolume?.name ?? draft.root);
  const resourceValue =
    draft.kind === 'database'
      ? t('tasks.wizard.summary.tablesValue', {
          db: draft.database ?? '',
          tables: draft.allTables ? t('tasks.wizard.summary.allTables') : t('tasks.wizard.summary.someTables', { count: draft.tables.length }),
        }) + (draft.structureOnly.length > 0 ? ` · ${t('tasks.wizard.summary.structureOnly', { count: draft.structureOnly.length })}` : '')
      : t('tasks.wizard.summary.filesValue', { root: draft.root, files: fileCount !== undefined ? new Intl.NumberFormat(locale).format(fileCount) : '—' });
  const o = draft.options;

  const rows: { step: StepId; label: string; value: ReactNode; locked?: boolean }[] = [
    { step: 'server', label: t('tasks.wizard.summary.server'), value: server ? `${server.name} · ${server.host}` : '—', locked: editing },
    { step: 'resource', label: t('tasks.wizard.summary.resource'), value: resourceValue, locked: editing && !canEditSelection(draft) },
    { step: 'schedule', label: t('tasks.wizard.summary.schedule'), value: describeSchedule(schedule, t, i18n.language) },
    { step: 'retention', label: t('tasks.wizard.summary.retention'), value: describeRetention(draft.retention, t, locale) },
    {
      step: 'destinations',
      label: td('task.summary'),
      value: where.copies > 0 ? td('task.summaryValue', { primary: where.primary, count: where.copies }) : td('task.summaryOnly', { primary: where.primary }),
    },
    ...(supportsIncremental(draft.kind)
      ? [{ step: 'options' as const, label: ti('mode.summary'), value: o.format === 'dedup' ? ti('mode.dedup') : ti('mode.zip') }]
      : []),
    {
      step: 'options',
      label: t('tasks.wizard.summary.options'),
      value:
        o.format === 'dedup' && supportsIncremental(draft.kind)
          ? t('tasks.wizard.summary.optionsValueIncremental', { retries: o.retries, timeout: o.timeoutMinutes })
          : t('tasks.wizard.summary.optionsValue', {
              method: o.method === 'zstd' ? t('tasks.wizard.options.zstd') : t('tasks.wizard.options.deflate'),
              level: o.compressionLevel,
              retries: o.retries,
              timeout: o.timeoutMinutes,
            }),
    },
    { step: 'options', label: t('tasks.wizard.summary.name'), value: draft.name },
  ];

  return (
    <div className="flex flex-col gap-6">
      <div>
        <h2 ref={titleRef} tabIndex={-1} data-step-title className="text-xl font-semibold tracking-[-0.02em] outline-none">
          {t('tasks.wizard.summary.title')}
        </h2>
        <p className="mt-1 text-sm text-fg-2">{editing ? t('tasks.wizard.summary.editBody') : t('tasks.wizard.summary.body')}</p>
      </div>
      <MiniSchematic
        draft={draft}
        server={server}
        local={local}
        title={title}
        access={access}
        sourceBytes={sourceBytes}
        scheduleLabel={describeSchedule(schedule, t, i18n.language)}
      />
      <dl className="divide-y divide-border-1 rounded-lg border border-border-1 bg-bg-2/60">
        {rows.map((r, i) => (
          <div key={`${r.step}-${i}`} className="grid grid-cols-[150px_1fr_auto] items-center gap-4 px-5 py-3">
            <dt className="text-sm text-fg-3">{r.label}</dt>
            <dd className="min-w-0 truncate text-sm text-fg-1">{r.value}</dd>
            {r.locked ? (
              <span className="w-[72px]" />
            ) : (
              <button
                type="button"
                onClick={() => onEdit(r.step)}
                aria-label={t('tasks.wizard.summary.editStep', { step: r.label })}
                className="inline-flex w-[72px] items-center justify-end gap-1 text-xs font-medium text-info hover:underline"
              >
                <PencilLine size={12} aria-hidden />
                {t('common.edit')}
              </button>
            )}
          </div>
        ))}
      </dl>
      <p className="flex items-center gap-2 text-sm text-fg-2">
        <CalendarClock size={15} className="text-ok" aria-hidden />
        {draft.enabled ? (
          <>
            {t('tasks.wizard.summary.next')}
            <span className="num text-fg-1">{next.data?.[0] ? formatDateTime(next.data[0], locale) : '—'}</span>
          </>
        ) : (
          t('tasks.wizard.summary.disabled')
        )}
      </p>
    </div>
  );
}

function MiniSchematic({
  draft,
  server,
  local,
  title,
  access,
  sourceBytes,
  scheduleLabel,
}: {
  draft: WizardDraft;
  server: ServerDto | undefined;
  local: LocalNodeDto | undefined;
  title: string;
  access: AccessKind | null;
  sourceBytes: number | undefined;
  scheduleLabel: string;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const Icon = draft.kind === 'database' ? Database : Folder;
  const enter = (i: number) => ({
    initial: reduced ? { opacity: 0 } : { opacity: 0, y: 10, scale: 0.97 },
    animate: { opacity: 1, y: 0, scale: 1 },
    transition: reduced ? reducedPreset : { ...spring.soft, delay: i * 0.18 },
  });
  return (
    <figure
      aria-label={t('tasks.wizard.summary.schematicLabel', { server: server?.name ?? '', resource: title })}
      className="relative flex items-center overflow-hidden rounded-lg border border-border-1 px-6 py-7"
      style={{ backgroundImage: 'radial-gradient(var(--grid-dot) 1px, transparent 1px)', backgroundSize: '18px 18px' }}
    >
      <motion.div {...enter(0)} className="relative min-w-0 flex-[1_1_200px] rounded-node border border-border-1 bg-bg-2 p-4 shadow-node">
        <div className="flex items-center gap-2">
          {server && <HealthDot health={server.health} label={t(`health.${server.health}`)} />}
          <span className="truncate text-md font-semibold">{server?.name}</span>
        </div>
        <p className="num mt-1 truncate text-xs text-fg-3">{server?.host}</p>
        {server && (
          <div className="mt-3">
            <AccessChips accesses={server.accesses} />
          </div>
        )}
      </motion.div>
      <Connector delay={0.3} reduced={reduced} />
      <motion.div {...enter(1)} className="relative min-w-0 flex-[1.2_1_240px] overflow-hidden rounded-node border border-ok/40 bg-bg-2 p-4 shadow-node">
        <span aria-hidden className="absolute top-0 bottom-0 left-0 w-[3px] bg-accent" />
        <div className="flex items-center gap-3">
          <span className="grid size-9 shrink-0 place-items-center rounded-full bg-tint-ok text-ok">
            <Icon size={16} aria-hidden />
          </span>
          <div className="min-w-0">
            <p className={draft.kind === 'files' ? 'num truncate text-[13.5px] font-semibold' : 'truncate text-[15px] font-semibold'}>{title}</p>
            <p className="num truncate text-xs text-fg-3">
              {access ? t(`access.${access}`) : ''}
              {sourceBytes !== undefined ? ` · ${formatBytes(sourceBytes, locale)}` : ''}
            </p>
          </div>
        </div>
        <p className="mt-3 truncate text-xs text-fg-2">{scheduleLabel}</p>
      </motion.div>
      <Connector delay={0.55} reduced={reduced} />
      <motion.div {...enter(2)} className="relative flex min-w-0 flex-[1.1_1_220px] items-center gap-3 rounded-[20px] border border-border-2 bg-bg-2 p-4 shadow-float">
        <MacSilhouette model={local?.model ?? 'mac-mini'} active width={64} />
        <div className="min-w-0">
          <p className="text-xs text-fg-3">{t('tasks.wizard.summary.thisMac')}</p>
          <p className="truncate text-sm font-semibold">{local?.hostName}</p>
          <p className="num truncate text-[11px] text-fg-3">{local?.repositoryPath}</p>
        </div>
      </motion.div>
    </figure>
  );
}

/** A line that draws itself, then particles that flow along it toward the Mac. */
function Connector({ delay, reduced }: { delay: number; reduced: boolean }) {
  const W = 76;
  return (
    <div className="relative h-10 shrink-0" style={{ width: W }} aria-hidden>
      <svg width={W} height={40} className="absolute inset-0 overflow-visible">
        <motion.path
          d={`M0 20 L${W - 6} 20`}
          stroke="var(--line-active)"
          strokeWidth={2.5}
          strokeLinecap="round"
          fill="none"
          initial={{ pathLength: reduced ? 1 : 0, opacity: reduced ? 0 : 1 }}
          animate={{ pathLength: 1, opacity: 1 }}
          transition={reduced ? reducedPreset : { ...draw, delay }}
        />
        <motion.path
          d={`M${W - 10} 15 L${W - 4} 20 L${W - 10} 25`}
          stroke="var(--line-active)"
          strokeWidth={2.5}
          strokeLinecap="round"
          strokeLinejoin="round"
          fill="none"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={reduced ? reducedPreset : { duration: 0.2, delay: delay + draw.duration }}
        />
      </svg>
      {!reduced &&
        [0, 0.73, 1.46].map((d) => (
          <span
            key={d}
            className="ms-particle absolute top-0 left-0 size-[5px] rounded-full bg-accent shadow-[0_0_8px_var(--line-active-glow)]"
            style={{ offsetPath: `path('M0 20 L${W - 8} 20')`, animationDelay: `${delay + draw.duration + d}s` }}
          />
        ))}
    </div>
  );
}
