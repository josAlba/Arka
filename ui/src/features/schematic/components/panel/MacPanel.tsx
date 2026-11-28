/** Summary of the repository on this Mac: location, space by server and versions. */
import { FolderInput, Lock, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { SchematicDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { MacSilhouette } from '../MacSilhouette';
import { navigate } from '@/app/router';
import { StatusLabel } from '@/features/destinations/components/DestinationCard';
import { DestinationIcon } from '@/features/destinations/components/DestinationIcon';
import { SpaceRing } from '@/features/destinations/components/SpaceRing';
import { spaceText, spaceTitle } from '@/features/destinations/model/quota';
import { useDestinationsUi } from '@/features/destinations/store';
import { usePlans } from '@/lib/ipc';
import { useDestinations } from '@/lib/ipc-destinations';
import { macDestinations, namesList } from '../../model/macDestinations';

export function MacPanel({ dto, onClose }: { dto: SchematicDto; onClose: () => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const local = dto.localNode;
  const byServer = dto.servers
    .map((s) => ({
      server: s,
      bytes: dto.resources.filter((r) => r.serverId === s.id).reduce((sum, r) => sum + r.storedBytes, 0),
    }))
    .filter((x) => x.bytes > 0)
    .sort((a, b) => b.bytes - a.bytes);
  const max = Math.max(1, ...byServer.map((x) => x.bytes));

  const facts: [string, string][] = [
    [t('panel.mac.location'), local.repositoryPath],
    [t('panel.mac.total'), formatBytes(local.totalBytes, locale)],
    [t('schematic.mac.freeLegend'), formatBytes(local.freeBytes, locale)],
    [t('schematic.mac.arka'), formatBytes(local.usedByArkaBytes, locale)],
    [t('panel.mac.versions'), formatNumber(local.versionCount, locale)],
    [t('dock.label'), String(local.activeRuns)],
  ];

  return (
    <>
      <header className="flex items-center gap-4 border-b border-border-1 px-5 pt-5 pb-4">
        <MacSilhouette model={local.model} active={local.activeRuns > 0} width={88} />
        <div className="min-w-0 flex-1">
          <p className="text-xs text-fg-3">{t(`model.${local.model}`)}</p>
          <h2 className="truncate text-xl font-semibold tracking-[-0.02em]">{local.hostName}</h2>
        </div>
        <IconButton label={t('panel.close')} icon={<X size={16} />} onClick={onClose} tooltip={false} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto">
        <section className="border-b border-border-1 px-5 py-4">
          <h3 className="mb-3 text-sm font-semibold">{t('panel.mac.title')}</h3>
          <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
            {facts.map(([k, v]) => (
              <div key={k} className="min-w-0">
                <dt className="text-xs text-fg-3">{k}</dt>
                <dd className="num mt-0.5 truncate text-sm">{v}</dd>
              </div>
            ))}
          </dl>
        </section>
        <DestinationsSection />
        <section className="px-5 py-4">
          <h3 className="mb-3 text-sm font-semibold">{t('panel.mac.byServer')}</h3>
          <ul className="flex flex-col gap-2.5">
            {byServer.map(({ server, bytes }, i) => (
              <li key={server.id} className="grid grid-cols-[96px_1fr_72px] items-center gap-3 text-xs">
                <span className="truncate text-fg-2">{server.name}</span>
                <span className="h-2 overflow-hidden rounded-full bg-hover">
                  <motion.span
                    className="block h-full origin-left rounded-full bg-ok"
                    initial={{ scaleX: reduced ? bytes / max : 0 }}
                    animate={{ scaleX: bytes / max }}
                    transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.18 + Math.min(i, stagger.listMax) * stagger.list }}
                  />
                </span>
                <span className="num text-right text-fg-1">{formatBytes(bytes, locale)}</span>
              </li>
            ))}
          </ul>
        </section>
      </div>
      <footer className="border-t border-border-1 px-5 py-4">
        <Tooltip content={t('panel.mac.changeUnavailable')}>
          <span tabIndex={0} className="inline-flex">
            <Button icon={<FolderInput size={14} aria-hidden />} disabled>
              {t('panel.mac.changeLocation')}
            </Button>
          </span>
        </Tooltip>
      </footer>
    </>
  );
}

/**
 * Every destination, Este Mac first (SDD §14.3): its kind, connection, space (against its maximum,
 * if it has one), versions and size, pending copies and the tasks that use it. Each row opens the
 * destination's detail. Without it, a copy to an external drive looked ignored from here.
 */
function DestinationsSection() {
  const { t } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const destinations = useDestinations();
  const plans = usePlans();
  const openDetail = useDestinationsUi((s) => s.openDetail);
  const rows = macDestinations(destinations.data ?? [], plans.data ?? []);
  const bytes = (n: number) => formatBytes(n, locale);
  return (
    <section className="border-b border-border-1 px-5 py-4" aria-labelledby="mac-destinations" data-testid="mac-destinations">
      <div className="mb-1 flex items-baseline justify-between gap-2">
        <h3 id="mac-destinations" className="text-sm font-semibold">
          {t('panel.mac.destinations')}
        </h3>
        <button
          type="button"
          onClick={() => navigate('destinations')}
          className="rounded-sm text-xs font-medium text-info underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-accent"
        >
          {t('panel.mac.allDestinations')}
        </button>
      </div>
      <p className="mb-3 text-xs text-fg-3">{t('panel.mac.destinationsHint')}</p>
      {!destinations.data ? (
        <div className="h-16" />
      ) : (
        <ul className="-mx-2 flex flex-col gap-0.5">
          {rows.map(({ destination: d, primaryOf, copyOf }, i) => (
            <motion.li
              key={d.id}
              initial={{ opacity: 0, y: reduced ? 0 : 4 }}
              animate={{ opacity: 1, y: 0 }}
              transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.12 + Math.min(i, stagger.listMax) * stagger.list }}
            >
              <button
                type="button"
                onClick={() => openDetail(d.id)}
                aria-label={t('panel.mac.openDestination', { name: d.name })}
                data-testid="mac-destination"
                className="flex w-full min-w-0 items-start gap-3 rounded-sm px-2 py-2 text-left transition-colors duration-150 hover:bg-hover focus-visible:outline-2 focus-visible:outline-accent"
              >
                <SpaceRing destination={d} size={32} label={spaceTitle(d, td, bytes)} />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="flex min-w-0 items-center gap-1.5">
                    <DestinationIcon kind={d.kind} size={14} className="shrink-0 text-fg-2" />
                    <span className="truncate text-sm font-medium text-fg-1">{d.name}</span>
                    {d.encrypted && <Lock size={11} className="shrink-0 text-fg-3" aria-label={td('card.encrypted')} />}
                  </span>
                  <span className="num truncate text-xs text-fg-3">
                    {t('panel.mac.versionsSize', { count: d.versions, size: bytes(d.usedByArka) })} · {spaceText(d, td, bytes)}
                  </span>
                  <span className="truncate text-xs text-fg-2">
                    {primaryOf.length === 0 && copyOf.length === 0
                      ? t('panel.mac.noTasks')
                      : [
                          primaryOf.length > 0 ? t('panel.mac.primaryOf', { tasks: namesList(primaryOf) }) : null,
                          copyOf.length > 0 ? t('panel.mac.copyOf', { tasks: namesList(copyOf) }) : null,
                        ]
                          .filter(Boolean)
                          .join(' · ')}
                  </span>
                </span>
                <span className="flex shrink-0 flex-col items-end gap-0.5">
                  <StatusLabel destination={d} />
                  {d.pending > 0 && <span className="text-xs text-warn">{t('panel.mac.pending', { count: d.pending })}</span>}
                </span>
              </button>
            </motion.li>
          ))}
        </ul>
      )}
    </section>
  );
}
