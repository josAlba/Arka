/**
 * A destination card (Destinos screen, SDD §14.4): icon of its kind, connection state (icon +
 * text, never colour alone), space ring, versions, pending copies and the at-rest padlock
 * slot. A click opens its detail.
 */
import { providerName } from '../model/cloud';
import { AlertTriangle, ArrowRightLeft, CheckCircle2, CircleSlash, Clock, Gauge, LockOpen, PlugZap, TrendingDown } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Badge, IconButton } from '@/design-system/primitives';
import { TONE_COLOR } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { statusTone } from '../model/destinations';
import { AtRestLock, DestinationIcon } from './DestinationIcon';
import { spaceText, spaceTitle } from '../model/quota';
import { SpaceRing } from './SpaceRing';
import { SpeedTierIcon } from './SpeedTierIcon';
import { warnsUnencrypted } from '../model/crypto';
import { DedupSpaceLine } from '@/features/incremental/components/DedupSpace';

export function StatusLabel({ destination: d }: { destination: DestinationDto }) {
  const { t } = useTranslation('destinations');
  const tone = statusTone(d);
  const Icon = tone === 'ok' ? CheckCircle2 : tone === 'err' ? AlertTriangle : tone === 'warn' ? PlugZap : CircleSlash;
  const status = d.mounted || d.status !== 'connected' ? d.status : 'disconnected';
  return (
    <span className="inline-flex items-center gap-1.5 text-xs" style={{ color: TONE_COLOR[tone] }}>
      <Icon size={13} aria-hidden />
      {t(`status.${status}`)}
    </span>
  );
}

export function DestinationCard({
  destination: d,
  index,
  onOpen,
  onTransfer,
}: {
  destination: DestinationDto;
  index: number;
  onOpen: () => void;
  /** "Transferir a otro destino…" (SDD §6.11.2). */
  onTransfer?: () => void;
}) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const tone = statusTone(d);
  const status = t(`status.${d.mounted || d.status !== 'connected' ? d.status : 'disconnected'}`);
  const bytes = (n: number) => formatBytes(n, locale);
  const space = spaceText(d, t, bytes);
  return (
    <div className="group relative">
    <motion.button
      type="button"
      onClick={onOpen}
      data-testid={`destination-card-${d.id}`}
      aria-label={t('card.aria', { name: d.name, kind: (providerName(d) ?? t(`kind.${d.kind}`)), status })}
      initial={reduced ? { opacity: 0 } : { opacity: 0, y: 10 }}
      animate={{ opacity: d.enabled ? 1 : 0.55, y: 0 }}
      transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className="relative flex h-full w-full flex-col gap-3 overflow-hidden rounded-node border border-border-1 bg-bg-2 p-4 pl-5 text-left shadow-node transition-colors hover:border-border-2 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-info"
    >
      <span aria-hidden className="absolute inset-y-0 left-0 w-[3px]" style={{ background: TONE_COLOR[tone], opacity: tone === 'ok' ? 0.5 : 1 }} />
      <div className="flex items-start gap-3">
        <span className="grid size-10 shrink-0 place-items-center rounded-full bg-bg-1 text-fg-1 ring-1 ring-border-1">
          <DestinationIcon kind={d.kind} size={19} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="flex items-center gap-1.5 truncate font-semibold text-fg-1">
            {d.name}
            <AtRestLock encrypted={d.encrypted} label={t('card.encrypted')} />
            <SpeedTierIcon speed={d.speed} focusable={false} />
          </p>
          <p className="truncate text-xs text-fg-3">
            {(providerName(d) ?? t(`kind.${d.kind}`))}
            {d.isDefault ? ` · ${t('card.default')}` : ''}
            {d.fileSystem ? ` · ${d.fileSystem.toUpperCase()}` : ''}
          </p>
          <div className="mt-1">
            <StatusLabel destination={d} />
          </div>
        </div>
        <SpaceRing destination={d} label={spaceTitle(d, t, bytes)} />
      </div>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-fg-2">
        <span className="num">{t('card.versions', { count: d.versions })}</span>
        <span className="num">{t('card.usedByArka', { size: formatBytes(d.usedByArka, locale) })}</span>
        <span className="num text-fg-3" title={spaceTitle(d, t, bytes)}>
          {space}
        </span>
      </div>
      <DedupSpaceLine destination={d} />
      <div className="flex flex-wrap items-center gap-2 text-xs">
        {d.pending > 0 && (
          <Badge tone="warn" icon={<Clock size={12} aria-hidden />}>
            {t('card.pending', { count: d.pending })}
          </Badge>
        )}
        {d.failed > 0 && (
          <Badge tone="err" icon={<AlertTriangle size={12} aria-hidden />}>
            {t('card.failed', { count: d.failed })}
          </Badge>
        )}
        {d.location.plainFtp && <Badge tone="warn">{t('card.plainFtp')}</Badge>}
        {warnsUnencrypted(d) && (
          <span data-testid="card-unencrypted">
            <Badge tone="neutral" icon={<LockOpen size={12} aria-hidden />}>
              {t('crypto.state.off')}
            </Badge>
          </span>
        )}
        {d.speed.degraded && (
          <Badge tone="neutral" icon={<TrendingDown size={12} aria-hidden />}>
            {t('speed.degraded')}
          </Badge>
        )}
        {d.quota && (
          <Badge tone={d.quotaExceeded ? 'err' : 'neutral'} icon={<Gauge size={12} aria-hidden />}>
            {d.quotaExceeded ? t('quota.badgeExceeded') : t('quota.badge')}
          </Badge>
        )}
        {d.transferId && (
          <Badge tone="info" icon={<ArrowRightLeft size={12} aria-hidden />}>
            {t('transfer.badge')}
          </Badge>
        )}
        <span className="text-fg-3">
          {d.lastDeliveryAt ? t('card.lastDelivery', { when: formatRelative(d.lastDeliveryAt, now, locale) }) : t('card.neverDelivered')}
        </span>
      </div>
    </motion.button>
    {onTransfer && !d.transferId && d.versions > 0 && (
      <span className="absolute right-3 bottom-3 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
        <IconButton size="sm" label={t('transfer.action', { name: d.name })} icon={<ArrowRightLeft size={14} />} onClick={onTransfer} />
      </span>
    )}
    </div>
  );
}
