/**
 * A transfer between destinations in progress or paused (SDD §6.11.2): the dock row and the
 * section of the destination panel. Bar (interpolated with `progressSpring`), state, versions,
 * speed, ETA, and Reanudar / Cancelar.
 */
import { ArrowRightLeft, Pause, Play, X } from 'lucide-react';
import { motion, useSpring } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { progressSpring } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { DestinationTransferDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatEta, formatPercent, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useCancelTransfer, useDeliveryLive, useResumeTransfer } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { isRunning, transferFraction } from '../model/transfer';

export function TransferRow({ transfer: tr, compact = false }: { transfer: DestinationTransferDto; compact?: boolean }) {
  const { t } = useTranslation('destinations');
  const { t: tc } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const live = useDeliveryLive((s) => s.transfers[tr.id]);
  const resume = useResumeTransfer();
  const cancel = useCancelTransfer();
  const toast = useToasts((s) => s.push);
  const fraction = transferFraction(tr, live);
  const bar = useSpring(fraction, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(fraction);
    else bar.set(fraction);
  }, [bar, fraction, reduced]);
  const running = isRunning(tr);
  const paused = tr.state === 'failed' && tr.resumable;
  const done = live?.versionsDone ?? tr.copied + tr.alreadyPresent + tr.tooLarge + tr.failed;
  const total = live?.versionsTotal ?? tr.versionsTotal;
  const title = t('transfer.dock', { from: tr.fromName, to: tr.toName });
  const fail = (e: unknown) => toast({ tone: 'err', text: tc('toast.commandFailed', { message: errorText(tc, e) }) });

  return (
    <div
      className={cx(
        'grid items-center gap-4 rounded-md px-4',
        compact ? 'h-11 grid-cols-[minmax(230px,1.5fr)_minmax(120px,1.6fr)_48px_minmax(96px,auto)_72px_52px_32px] hover:bg-hover' : 'grid-cols-[1fr_auto] gap-y-2 py-1',
      )}
      role="group"
      aria-label={t('transfer.dockAria', { from: tr.fromName, to: tr.toName })}
      data-testid={`transfer-row-${tr.id}`}
    >
      <span className="flex min-w-0 items-center gap-2 text-sm">
        {paused ? <Pause size={14} className="shrink-0 text-warn" aria-hidden /> : <ArrowRightLeft size={14} className="shrink-0 text-ok" aria-hidden />}
        <span className="truncate font-medium text-fg-1">{title}</span>
        {!compact && <span className="truncate text-fg-3">· {t(`transfer.state.${tr.state}`)}</span>}
      </span>
      {!compact && (
        <span className="flex items-center gap-1">
          {paused && (
            <IconButton
              size="sm"
              label={t('transfer.resume')}
              icon={<Play size={14} />}
              disabled={resume.isPending}
              onClick={() => resume.mutate(tr.id, { onSuccess: () => toast({ tone: 'info', text: t('transfer.resumed') }), onError: fail })}
            />
          )}
          {(running || paused) && (
            <IconButton
              size="sm"
              label={t('transfer.cancel')}
              icon={<X size={14} />}
              disabled={cancel.isPending}
              onClick={() => cancel.mutate(tr.id, { onSuccess: () => toast({ tone: 'info', text: t('transfer.cancelled') }), onError: fail })}
            />
          )}
        </span>
      )}
      <span
        className={cx('h-1.5 overflow-hidden rounded-full bg-hover', !compact && 'col-span-2')}
        role="progressbar"
        aria-valuenow={Math.round(fraction * 100)}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-label={title}
      >
        <motion.span className={cx('block h-full origin-left rounded-full', paused ? 'bg-warn' : 'transfer-fill')} style={{ scaleX: bar }} />
      </span>
      {compact ? (
        <>
          <span className="num text-right text-sm font-medium text-fg-1">{formatPercent(fraction, locale)}</span>
          <span className="truncate text-xs text-fg-2">{paused ? t('transfer.state.failed') : t(`transfer.state.${tr.state}`)}</span>
          <span className="num text-right text-xs text-fg-2">{live && live.throughputBps > 0 ? formatThroughput(live.throughputBps, locale) : ''}</span>
          <span className="num text-right text-xs text-fg-3">{live?.etaS !== undefined ? formatEta(live.etaS) : ''}</span>
          {paused ? (
            <IconButton size="sm" label={t('transfer.resume')} icon={<Play size={14} />} onClick={() => resume.mutate(tr.id, { onError: fail })} />
          ) : (
            <IconButton size="sm" label={t('transfer.cancel')} icon={<X size={14} />} disabled={cancel.isPending} onClick={() => cancel.mutate(tr.id, { onError: fail })} />
          )}
        </>
      ) : (
        <p className="tnum col-span-2 text-xs text-fg-3">
          {t('transfer.progress', { done, total })}
          {live && live.throughputBps > 0 ? ` · ${formatThroughput(live.throughputBps, locale)}` : ''}
          {live?.etaS !== undefined ? ` · ${formatEta(live.etaS)}` : ''}
          {paused && tr.reason ? ` · ${t('transfer.paused', { reason: tr.reason })}` : ''}
        </p>
      )}
    </div>
  );
}
