/**
 * The transfer queue (SDD §14.12): each upload, download and deletion with its progress
 * (interpolated), speed and ETA; cancel while it runs, retry after a failure. The bar only
 * moves with `transform` (scaleX); with reduced motion it jumps.
 */
import { ArrowDownToLine, ArrowUpFromLine, CircleCheck, CircleX, RotateCcw, Trash2, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { progressSpring, reduced as reducedPreset } from '@/design-system/motion';
import { Button, IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { TransferDto } from '@/lib/contracts-files';
import { formatBytes, formatEta, formatPercent } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useTransferActions, useTransfersLive } from '@/lib/ipc-files';

const KIND_ICON = { upload: ArrowUpFromLine, download: ArrowDownToLine, delete: Trash2 } as const;

export function TransfersPanel({ onClose }: { onClose(): void }) {
  const { t } = useTranslation('files');
  const transfers = useTransfersLive((s) => s.transfers);
  const actions = useTransferActions();
  const finished = transfers.some((x) => ['succeeded', 'failed', 'cancelled'].includes(x.state));
  return (
    <section aria-label={t('transfers.title')} className="flex w-[360px] shrink-0 flex-col border-l border-border-1 bg-bg-1" data-testid="transfers-panel">
      <header className="flex items-center gap-2 border-b border-border-1 px-4 py-3">
        <h3 className="flex-1 text-sm font-semibold">{t('transfers.title')}</h3>
        {finished && (
          <Button size="sm" variant="ghost" onClick={() => void actions.clear()}>
            {t('transfers.clear')}
          </Button>
        )}
        <IconButton label={t('window.close')} icon={<X size={14} />} size="sm" onClick={onClose} tooltip={false} />
      </header>
      {transfers.length === 0 ? (
        <p className="p-6 text-center text-sm text-fg-3">{t('transfers.empty')}</p>
      ) : (
        <ul className="min-h-0 flex-1 overflow-y-auto">
          {transfers.map((x) => (
            <TransferRow key={x.id} transfer={x} />
          ))}
        </ul>
      )}
    </section>
  );
}

function TransferRow({ transfer: x }: { transfer: TransferDto }) {
  const { t } = useTranslation('files');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const actions = useTransferActions();
  const Icon = KIND_ICON[x.kind];
  const fraction = x.bytesTotal ? Math.min(1, x.bytesDone / x.bytesTotal) : x.itemsTotal ? Math.min(1, x.itemsDone / x.itemsTotal) : 0;
  const status =
    x.state === 'running'
      ? x.error && x.transient
        ? t('transfers.state.retrying', { error: x.error })
        : x.etaS !== undefined && x.throughputBps > 0
          ? t('transfers.state.running', { percent: formatPercent(fraction, locale), speed: formatBytes(x.throughputBps, locale), eta: formatEta(x.etaS) })
          : t('transfers.state.runningNoEta', { percent: formatPercent(fraction, locale) })
      : x.state === 'failed'
        ? t('transfers.state.failed', { error: x.error ?? '' })
        : t(`transfers.state.${x.state}`);
  const tone = x.state === 'failed' ? 'text-err' : x.state === 'succeeded' ? 'text-ok' : 'text-fg-3';
  return (
    <li className="border-b border-border-1 px-4 py-3 last:border-b-0" data-testid={`transfer-${x.id}`} data-state={x.state}>
      <div className="flex items-center gap-2.5">
        <span className="grid size-7 shrink-0 place-items-center rounded-full bg-hover text-fg-2" aria-hidden>
          {x.state === 'succeeded' ? <CircleCheck size={14} className="text-ok" /> : x.state === 'failed' ? <CircleX size={14} className="text-err" /> : <Icon size={14} />}
        </span>
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-medium" title={x.from}>
            <span className="sr-only">{t(`transfers.kind.${x.kind}`)}: </span>
            {x.label}
          </p>
          <p className={`num truncate text-xs ${tone}`}>{status}</p>
          {x.to && <p className="num truncate text-2xs text-fg-3" title={x.to}>{t('transfers.to', { to: `${x.serverName}:${x.to}` })}</p>}
        </div>
        {(x.state === 'running' || x.state === 'queued') && (
          <IconButton size="sm" label={t('transfers.cancel', { label: x.label })} icon={<X size={13} />} onClick={() => void actions.cancel(x.id)} />
        )}
        {(x.state === 'failed' || x.state === 'cancelled') && (
          <IconButton size="sm" label={t('transfers.retry', { label: x.label })} icon={<RotateCcw size={13} />} onClick={() => void actions.retry(x.id)} />
        )}
      </div>
      {(x.state === 'running' || x.state === 'queued') && (
        <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hover" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(fraction * 100)} aria-label={x.label}>
          <motion.div
            className="h-full origin-left rounded-full transfer-fill"
            initial={false}
            animate={{ scaleX: fraction }}
            transition={reduced ? reducedPreset : progressSpring}
          />
        </div>
      )}
    </li>
  );
}
