/** Panel of a resource: status, live progress, facts, contents, versions and actions. */
import { guardRunNow } from '@/features/daily/copyGuard';
import { Database, FolderOpen, FolderSearch, Folder, PanelsTopLeft, PencilLine, Pause, Play, ScrollText, X } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { PlanDetailDto, ResourceNodeDto, ServerNodeDto } from '@/lib/contracts';
import { formatBytes, formatDateTime, formatDuration, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useCancelRun, useCapabilities, usePlanDetail, useRevealInFinder, useRunPlanNow, useSetPlanEnabled } from '@/lib/ipc';
import { useLiveStore, useRunProgress } from '@/lib/live-store';
import { navigate } from '@/app/router';
import { useToasts } from '@/shell/toasts';
import { errorText } from '@/lib/errors';
import { useCatalogUi } from '@/features/catalog/store';
import { useTasksUi } from '@/features/tasks/store';
import { RestoreActions } from '@/features/restore/components/RestoreActions';
import { exploreFiles } from '@/features/files/entry';
import { engineLabel } from '../../model/labels';
import { StateBadge } from '../StateBadge';
import { Breakdown } from './Breakdown';
import { LiveRun } from './LiveRun';
import { VersionTimeline } from './VersionTimeline';
import { PlanHistory } from '@/features/charts/components/PlanHistory';

export function ResourcePanel({
  resource: fallback,
  server: fallbackServer,
  onClose,
}: {
  resource: ResourceNodeDto;
  server: ServerNodeDto | undefined;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const detail = usePlanDetail(fallback.id);
  // The schematic read model is fresher for live fields; the detail adds history.
  const r = fallback;
  const server = detail.data?.server ?? fallbackServer;
  const Icon = r.kind === 'database' ? Database : Folder;

  return (
    <>
      <header className="flex items-start gap-3 border-b border-border-1 px-5 pt-5 pb-4">
        <span className="grid size-10 shrink-0 place-items-center rounded-md bg-hover text-fg-2">
          <Icon size={18} aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h2 className={r.kind === 'files' ? 'num truncate text-lg font-semibold' : 'truncate text-xl font-semibold tracking-[-0.02em]'}>
            {r.title}
          </h2>
          <p className="truncate text-xs text-fg-3">
            {engineLabel(r, t(`access.${r.access}`))} · {server?.name ?? ''} <span className="num">{server?.host ?? ''}</span>
          </p>
        </div>
        <IconButton label={t('panel.close')} icon={<X size={16} />} onClick={onClose} tooltip={false} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
        <Sections resource={r} detail={detail.data} />
      </div>
      <RestoreActions resource={r} serverName={server?.name ?? ''} />
      <Actions resource={r} detail={detail.data} />
    </>
  );
}

function Section({ title, index, children, aside }: { title: string; index: number; children: ReactNode; aside?: ReactNode }) {
  const { reduced } = useMotionPreference();
  return (
    <motion.section
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: 0.16 + Math.min(index, stagger.listMax) * stagger.list }}
      className="border-b border-border-1 px-5 py-4 last:border-b-0"
    >
      <div className="mb-3 flex items-baseline justify-between gap-2">
        <h3 className="text-sm font-semibold text-fg-1">{title}</h3>
        {aside}
      </div>
      {children}
    </motion.section>
  );
}

function Sections({ resource: r, detail }: { resource: ResourceNodeDto; detail: PlanDetailDto | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const progress = useRunProgress(r.lineState === 'copying' ? r.id : undefined);

  const facts: [string, ReactNode][] = [
    [t('panel.size'), r.sizeBytes !== undefined ? formatBytes(r.sizeBytes, locale) : '—'],
    [t('panel.stored'), formatBytes(r.storedBytes, locale)],
    [t('panel.schedule'), <span className="font-sans">{r.scheduleLabel}</span>],
    [
      t('panel.last'),
      r.lastRun ? `${formatRelative(r.lastRun.at, now, locale)} · ${formatDuration(r.lastRun.durationMs, locale)}` : '—',
    ],
    [t('panel.next'), r.nextRunAt ? formatDateTime(r.nextRunAt, locale) : '—'],
    [t('panel.retention'), <span className="font-sans">{detail?.retentionLabel ?? '—'}</span>],
  ];

  return (
    <>
      <Section title={t('panel.status')} index={0} aside={<StateBadge state={r.lineState} />}>
        {progress ? (
          <LiveRun progress={progress} />
        ) : r.lastRun?.outcome === 'failed' && r.lastRun.error ? (
          <div className="rounded-sm border border-err/30 bg-tint-err px-3 py-2.5 text-xs leading-relaxed text-fg-1">
            <p className="mb-1 font-semibold text-err">{t('panel.lastError')}</p>
            {r.lastRun.error}
          </div>
        ) : (
          <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
            {facts.slice(0, 2).map(([k, v]) => (
              <Fact key={k} label={k} value={v} />
            ))}
          </dl>
        )}
      </Section>
      <Section title={t('panel.facts')} index={1}>
        <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
          {facts.map(([k, v]) => (
            <Fact key={k} label={k} value={v} />
          ))}
        </dl>
      </Section>
      {detail && detail.breakdown.length > 0 && (
        <Section title={r.kind === 'database' ? t('panel.tables') : t('panel.fileTypes')} index={2}>
          <Breakdown items={detail.breakdown} />
        </Section>
      )}
      <Section title={t('panel.versions')} index={3}>
        {detail ? <VersionTimeline versions={detail.versions} /> : <div className="h-24" />}
      </Section>
      <Section title={t('panel.history')} index={4}>
        <PlanHistory planId={r.id} />
      </Section>
    </>
  );
}

function Fact({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-xs text-fg-3">{label}</dt>
      <dd className="num mt-0.5 truncate text-sm text-fg-1">{value}</dd>
    </div>
  );
}

function Actions({ resource: r, detail }: { resource: ResourceNodeDto; detail: PlanDetailDto | undefined }) {
  const { t } = useTranslation();
  const caps = useCapabilities();
  const reveal = useRevealInFinder();
  // The Finder opens on the newest copy of the task (its folder holds them all).
  const newest = detail?.versions.find((v) => v.status === 'available');
  const run = useRunPlanNow();
  const cancel = useCancelRun();
  const setEnabled = useSetPlanEnabled();
  const toast = useToasts((s) => s.push);
  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });
  const cancelling = useLiveStore((s) => s.cancelling[r.id] === true);
  const showPlanLog = useCatalogUi((s) => s.showPlanLog);
  const openEdit = useTasksUi((s) => s.openEdit);
  const copying = r.lineState === 'copying' && r.activeRunId;

  return (
    <footer className="flex flex-wrap items-center gap-2 border-t border-border-1 px-5 py-4">
      {copying ? (
        <Button
          variant="danger"
          icon={<X size={14} aria-hidden />}
          disabled={cancelling}
          onClick={() => r.activeRunId && cancel.mutate(r.activeRunId, { onError: fail })}
        >
          {cancelling ? t('dock.cancelling') : t('panel.cancel')}
        </Button>
      ) : (
        <Button
          variant="primary"
          icon={<Play size={14} aria-hidden />}
          disabled={!r.enabled || run.isPending}
          onClick={() =>
            void guardRunNow(r.id, r.title, () =>
              run.mutate(r.id, {
                onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
              }),
            )
          }
        >
          {t('panel.copyNow')}
        </Button>
      )}
      <Button
        icon={r.enabled ? <Pause size={14} aria-hidden /> : <Play size={14} aria-hidden />}
        onClick={() => setEnabled.mutate({ planId: r.id, enabled: !r.enabled }, { onError: fail })}
      >
        {r.enabled ? t('panel.pause') : t('panel.activate')}
      </Button>
      <div className="ml-auto flex items-center gap-1">
        <IconButton
          label={t('panel.viewLog')}
          icon={<ScrollText size={15} />}
          onClick={() => {
            showPlanLog(r.id);
            navigate('catalog');
          }}
        />
        {r.kind === 'files' && <ExploreHere resource={r} />}
        <IconButton label={t('tasks.detail.open', { name: r.title })} icon={<PanelsTopLeft size={15} />} onClick={() => navigate('tasks', r.id)} />
        <IconButton label={t('panel.edit')} icon={<PencilLine size={15} />} onClick={() => openEdit(r.id)} />
        {caps.revealInFinder ? (
          <IconButton
            label={newest ? t('panel.showInFinder') : t('panel.noVersions')}
            icon={<FolderOpen size={15} />}
            disabled={!newest || reveal.isPending}
            onClick={() =>
              newest &&
              reveal.mutate(newest.id, {
                onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
              })
            }
          />
        ) : (
          <Tooltip content={t('panel.finderUnavailable')}>
            <span tabIndex={0} className="inline-flex">
              <IconButton label={t('panel.showInFinder')} icon={<FolderOpen size={15} />} disabled tooltip={false} />
            </span>
          </Tooltip>
        )}
      </div>
    </footer>
  );
}

/** "Explorar ficheros aquí": the explorer opens at the root of the task (SDD §14.12). */
function ExploreHere({ resource }: { resource: ResourceNodeDto }) {
  const { t } = useTranslation('files');
  const access = resource.access === 'sftp' || resource.access === 'ftp' || resource.access === 'local' ? resource.access : null;
  if (!access) return null;
  return <IconButton label={t('entry.openHere')} icon={<FolderSearch size={15} />} onClick={() => exploreFiles(resource.serverId, resource.title, access)} />;
}
