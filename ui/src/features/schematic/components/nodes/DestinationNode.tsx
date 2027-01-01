/**
 * A destination of the fourth column (SDD §14.3 "Destinos"): icon of its kind, name, at-rest
 * padlock slot, space ring, versions and "última entrega hace X", and its pending copies. A
 * volume that comes back slides in from the right (`spring.soft`) while its line draws; one
 * that goes away stays in place with "desconectado desde …" (the line crossfades to offline).
 */
import { providerName } from '@/features/destinations/model/cloud';
import type { Node, NodeProps } from '@xyflow/react';
import { Clock, Lock, LockOpen, PlugZap } from 'lucide-react';
import { motion, useAnimate } from 'motion/react';
import { memo, useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { ACCENT_HUE } from '@/design-system/identity';
import { spring } from '@/design-system/motion';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useDeliveryLive } from '@/lib/ipc-destinations';
import { AtRestLock, DestinationIcon } from '@/features/destinations/components/DestinationIcon';
import { SpeedTierIcon } from '@/features/destinations/components/SpeedTierIcon';
import { warnsUnencrypted } from '@/features/destinations/model/crypto';
import { SpaceRing } from '@/features/destinations/components/SpaceRing';
import { spaceTitle } from '@/features/destinations/model/quota';
import { NODE_SIZE, type DestinationNodeData } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';
import { deliveryState } from '../../model/delivery';
import { NodeCard } from './NodeCard';

export type DestinationFlowNode = Node<DestinationNodeData, 'destination'>;

/** Slide distance of a volume that is plugged in. */
const SLIDE_PX = 56;

function DestinationNodeImpl({ data }: NodeProps<DestinationFlowNode>) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const d = data.destination;
  const tones = useIdentityTones(ACCENT_HUE);
  const live = useDeliveryLive((s) => s.byDestination[d.id]);
  const state = deliveryState(d.lineState, live !== undefined);
  const lit = useOnRoute({ destinationId: d.id, planIds: data.planIds, serverIds: data.serverIds });
  const [scope, animate] = useAnimate<HTMLDivElement>();

  // Plugged in again: the node enters from the right edge.
  const wasMounted = useRef(d.mounted);
  useEffect(() => {
    if (d.mounted && !wasMounted.current && scope.current) {
      void animate(scope.current, reduced ? { opacity: [0, 1] } : { x: [SLIDE_PX, 0], opacity: [0, 1] }, reduced ? { duration: 0.12 } : spring.soft);
    }
    wasMounted.current = d.mounted;
  }, [d.mounted, reduced, animate, scope]);

  const offline = state === 'offline';
  const space = spaceTitle(d, t, (n) => formatBytes(n, locale));
  const status = offline
    ? d.statusSince
      ? t('schematic.disconnectedSince', { when: formatRelative(d.statusSince, now, locale) })
      : t('status.disconnected')
    : d.lastDeliveryAt
      ? t('card.lastDelivery', { when: formatRelative(d.lastDeliveryAt, now, locale) })
      : t('card.neverDelivered');

  return (
    <motion.div
      ref={scope}
      initial={reduced ? { opacity: 0 } : { x: SLIDE_PX, opacity: 0 }}
      animate={{ x: 0, opacity: 1 }}
      transition={reduced ? { duration: 0.12 } : { ...spring.soft, delay: 0.1 + data.index * 0.05 }}
      data-testid={`destination-node-${d.id}`}
      data-mounted={d.mounted ? 'true' : 'false'}
    >
      <NodeCard
        width={NODE_SIZE.destination.width}
        height={NODE_SIZE.destination.height}
        tones={tones}
        state={state}
        edgeStrength={state === 'healthy' ? 'subtle' : 'strong'}
        halo={state === 'copying'}
        lit={lit}
        opacity={d.enabled ? 1 : 0.5}
        desaturate={offline || !d.enabled}
        source={false}
        target
        label={t('schematic.nodeAria', { name: d.name, kind: (providerName(d) ?? t(`kind.${d.kind}`)), state: status })}
        className="cursor-pointer"
      >
        <div className="flex h-full flex-col justify-between p-3 pl-4">
          <div className="flex items-start gap-2.5">
            <span className="relative grid size-11 shrink-0 place-items-center rounded-md bg-[var(--signal)]/10 text-[var(--signal)]">
              <DestinationIcon kind={d.kind} size={21} />
              {/* At rest (SDD §14.3): a closed lock with a ring of its colour when it encrypts; an
                  open grey one on a medium that can get lost and keeps copies in clear. */}
              {d.encrypted ? (
                <span
                  className="absolute -right-1 -bottom-1 grid size-[15px] place-items-center rounded-full bg-bg-0"
                  style={{ boxShadow: `0 0 0 1.5px ${tones.base}` }}
                  data-testid="destination-lock-badge"
                  aria-hidden
                >
                  <Lock size={9} strokeWidth={2.6} style={{ color: tones.base }} />
                </span>
              ) : (
                warnsUnencrypted(d) && (
                  <span className="absolute -right-1 -bottom-1 grid size-[15px] place-items-center rounded-full bg-bg-0 text-fg-3 ring-1 ring-border-1" data-testid="destination-open-lock" aria-hidden>
                    <LockOpen size={9} strokeWidth={2.4} />
                  </span>
                )
              )}
            </span>
            <div className="min-w-0 flex-1">
              <p className="flex items-center gap-1.5 truncate text-lg font-semibold text-fg-1">
                <span className="truncate">{d.name}</span>
                <AtRestLock encrypted={d.encrypted} label={t('card.encrypted')} />
                <SpeedTierIcon speed={d.speed} focusable={false} />
              </p>
              <p className="truncate text-sm text-fg-2">{(providerName(d) ?? t(`kind.${d.kind}`))}</p>
            </div>
            <SpaceRing destination={d} size={34} label={space} />
          </div>
          <p className="flex items-center gap-1.5 truncate border-t border-border-1 pt-2 text-sm text-fg-2">
            {offline ? <PlugZap size={12} aria-hidden className="shrink-0 text-fg-3" /> : <Clock size={12} aria-hidden className="shrink-0 text-fg-3" />}
            <span className="truncate">{status}</span>
          </p>
          <div className="tnum flex items-center gap-2 text-2xs text-fg-3">
            <span>{t('card.versions', { count: d.versions })}</span>
            {d.quota && (
              <span className={d.quotaExceeded ? 'text-err' : undefined} data-testid="destination-node-quota">
                {t('quota.ringText', { used: formatBytes(d.usedByArka, locale), max: formatBytes(d.quota.maxBytes, locale) })}
              </span>
            )}
            {d.pending > 0 && (
              <span className="rounded-full bg-bg-1 px-1.5 py-px text-fg-1 ring-1 ring-border-1" data-testid="destination-node-pending">
                {t('schematic.pendingShort', { count: d.pending })}
              </span>
            )}
          </div>
        </div>
      </NodeCard>
    </motion.div>
  );
}

export const DestinationNode = memo(DestinationNodeImpl);
