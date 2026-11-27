/** Summary of the repository on this Mac: location, space by server and versions. */
import { FolderInput, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { SchematicDto } from '@/lib/contracts';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { MacSilhouette } from '../MacSilhouette';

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
