/**
 * The restores in the bottom dock (SDD §14.9): one row per job with its overall bar, and a
 * sub-bar per item with its phase, in the identity colour of the server. Hovering a row lights
 * the lines it writes into; clicking it opens the job on the Restore screen.
 */
import { RotateCcw, X } from 'lucide-react';
import { motion, useSpring } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { useShallow } from 'zustand/react/shallow';
import { cx } from '@/design-system/cx';
import { progressSpring } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSchematicUi } from '@/features/schematic/store';
import type { RestoreItemDto, RestoreProgressDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatEta, formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCancelRestore, useRestoreDetail, useServers } from '@/lib/ipc';
import { restoreFraction, useRestoreLive, type LiveRestore } from '@/lib/restore-live';
import { useToasts } from '@/shell/toasts';
import { useRestoreUi } from '../store';
import { itemTitle } from './labels';

export function RestoreDockRow({ job }: { job: LiveRestore }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const detail = useRestoreDetail(job.restoreId);
  const servers = useServers();
  const progress = useRestoreLive(useShallow((s) => Object.values(s.progressByItem).filter((p) => p.restoreId === job.restoreId)));
  const cancel = useCancelRestore();
  const toast = useToasts((s) => s.push);
  const setHover = useSchematicUi((s) => s.setHover);
  const follow = useRestoreUi((s) => s.follow);
  const open = (id: string) => {
    follow(id);
    navigate('restore');
  };
  const d = detail.data;
  const serverId = d?.summary.servers[0]?.id ?? Object.values(job.items).find((i) => i.serverId)?.serverId;
  const server = servers.data?.find((s) => s.id === serverId);
  const tones = useIdentityTones(server?.identity.hue);
  const items = d?.items ?? [];
  const done = progress.reduce((s, p) => s + p.bytesDone, 0);
  const totalBytes = progress.reduce((s, p) => s + (p.bytesTotal ?? 0), 0);
  const finished = items.filter((i) => (job.items[i.id]?.state ?? i.state) === 'succeeded').length;
  const fraction = items.length > 0 ? (finished + (totalBytes > 0 ? done / totalBytes : 0)) / items.length : 0;
  const throughput = progress.reduce((s, p) => s + p.throughputBps, 0);
  const eta = progress.map((p) => p.etaS).filter((x): x is number => x !== undefined);
  const title = d?.summary.title ?? '';
  const planIds = items.map((i) => i.resourcePlanId).filter((x): x is string => Boolean(x));

  return (
    <div
      className="flex flex-col gap-1 rounded-md px-4 py-1.5 transition-colors hover:bg-hover"
      onMouseEnter={() => serverId && setHover({ kind: 'plans', planIds, serverId })}
      onMouseLeave={() => setHover(null)}
      data-restore-row={job.restoreId}
    >
      <div className="grid h-8 grid-cols-[minmax(230px,1.5fr)_minmax(120px,1.6fr)_48px_minmax(96px,auto)_72px_52px_32px] items-center gap-4">
        <button type="button" onClick={() => open(job.restoreId)} className="flex min-w-0 items-center gap-2 text-left text-sm">
          <RotateCcw size={14} className={cx('shrink-0', !job.cancelling && 'loop-spin-reverse')} style={{ color: tones.vivid }} aria-hidden />
          <span className="truncate font-medium text-fg-1">{title || t('restore.dock.title')}</span>
          <span className="truncate text-fg-3">{server?.name}</span>
        </button>
        <Bar fraction={fraction} color={tones.vivid} label={title} height="h-1.5" />
        <span className="num text-right text-sm font-medium text-fg-1">{formatPercent(fraction, locale)}</span>
        <span className="truncate text-xs text-fg-2">{job.cancelling ? t('restore.job.cancelling') : t('restore.dock.title')}</span>
        <span className="num text-right text-xs text-fg-2">{throughput > 0 ? formatThroughput(throughput, locale) : ''}</span>
        <span className="num text-right text-xs text-fg-3">{eta.length > 0 ? formatEta(Math.max(...eta)) : ''}</span>
        <IconButton
          size="sm"
          label={t('restore.dock.cancel', { title })}
          icon={<X size={14} />}
          disabled={job.cancelling}
          onClick={() => cancel.mutate(job.restoreId, { onError: (e) => toast({ tone: 'err', text: t('restore.toast.cancelFailed', { message: errorText(t, e) }) }) })}
        />
      </div>
      {items.length > 1 && (
        <ul className="grid gap-x-6 gap-y-0.5 pb-0.5 pl-[22px]" style={{ gridTemplateColumns: `repeat(${Math.min(items.length, 3)}, minmax(0, 1fr))` }}>
          {items.map((item) => (
            <SubBar key={item.id} item={item} job={job} progress={progress.find((p) => p.itemId === item.id)} color={tones.vivid} />
          ))}
        </ul>
      )}
    </div>
  );
}

function SubBar({ item, job, progress, color }: { item: RestoreItemDto; job: LiveRestore; progress: RestoreProgressDto | undefined; color: string }) {
  const { t } = useTranslation();
  const live = job.items[item.id];
  const state = live?.state ?? item.state;
  const phase = progress?.phase ?? live?.phase;
  const fraction = progress ? restoreFraction(progress) : state === 'succeeded' ? 1 : 0;
  return (
    <li className="flex min-w-0 items-center gap-2 text-[11px]" data-dock-item={item.id}>
      <span className={cx('w-24 shrink-0 truncate', item.kind === 'files' && 'num')} title={itemTitle(item)}>
        {itemTitle(item)}
      </span>
      <Bar fraction={fraction} color={state === 'failed' ? 'var(--line-err)' : color} label={itemTitle(item)} height="h-1" />
      <span className="w-28 shrink-0 truncate text-fg-3">{state === 'running' && phase ? t(`restore.phase.${phase}`) : t(`restore.itemState.${state}`)}</span>
    </li>
  );
}

function Bar({ fraction, color, label, height }: { fraction: number; color: string; label: string; height: string }) {
  const { reduced } = useMotionPreference();
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);
  return (
    <span className={cx('min-w-0 flex-1 overflow-hidden rounded-full bg-hover', height)} role="progressbar" aria-valuenow={Math.round(fraction * 100)} aria-valuemin={0} aria-valuemax={100} aria-label={label}>
      <motion.span className="block h-full origin-left rounded-full" style={{ scaleX: bar, background: color }} />
    </span>
  );
}
