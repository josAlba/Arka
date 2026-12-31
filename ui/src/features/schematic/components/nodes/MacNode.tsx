/**
 * "Este Mac" — the hub every line converges on: real host name, model
 * silhouette, storage usage, versions and active copies.
 * When a copy finishes, a green wave (`celebrate`) and a count-up.
 */
import { Handle, Position, type Node, type NodeProps } from '@xyflow/react';
import { AnimatePresence, motion, useSpring } from 'motion/react';
import { memo, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { celebrate, progressSpring, reduced as reducedPreset, spring } from '@/design-system/motion';
import { CountUp } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { NODE_SIZE, type MacNodeData } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';
import { useCelebration } from '../../hooks/useRunSignals';
import { useLowDetail } from '../../hooks/useLowDetail';
import { HubDevice } from '../HubDevice';

export type MacFlowNode = Node<MacNodeData, 'mac'>;


function MacNodeImpl({ data }: NodeProps<MacFlowNode>) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const { local, empty } = data;
  const lit = useOnRoute({ isMac: true });
  const celebration = useCelebration(null, 900);
  const used = local.totalBytes > 0 ? Math.max(0, Math.min(1, 1 - local.freeBytes / local.totalBytes)) : 0;
  const bar = useSpring(used, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(used);
    else bar.set(used);
  }, [bar, reduced, used]);
  const active = local.activeRuns > 0;
  const low = useLowDetail();

  return (
    <div
      style={{ width: NODE_SIZE.mac.width, height: NODE_SIZE.mac.height, opacity: lit ? 1 : 0.3 }}
      className="transition-opacity"
    >
      <Handle type="target" position={Position.Left} isConnectable={false} />
      {/* Lines towards the destinations of the fourth column (SDD §14.3 "Destinos"). */}
      <Handle type="source" position={Position.Right} isConnectable={false} />
      {empty && !reduced && (
        <>
          <span aria-hidden className="loop-halo pointer-events-none absolute inset-0 rounded-[28px] border border-ok/40" />
          <span
            aria-hidden
            className="loop-halo pointer-events-none absolute inset-0 rounded-[28px] border border-ok/30"
            style={{ animationDelay: '1.6s' }}
          />
        </>
      )}
      <motion.div
        role="group"
        aria-label={t('schematic.mac.aria', {
          name: local.hostName,
          free: formatBytes(local.freeBytes, locale),
          versions: local.versionCount,
          active: local.activeRuns,
        })}
        initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.94, x: 24 }}
        animate={{ opacity: 1, scale: 1, x: 0 }}
        transition={reduced ? reducedPreset : spring.soft}
        className="node-card relative flex h-full w-full flex-col items-center justify-start text-center"
      >
        {/* Celebrate: a brief green halo on the whole card. */}
        <AnimatePresence>
          {celebration !== null && !reduced && (
            <motion.span
              key={celebration}
              aria-hidden
              className="pointer-events-none absolute inset-x-0 top-[125px] h-[186px] rounded-full"
              style={{ boxShadow: '0 0 0 1.5px var(--line-active), 0 0 36px -4px var(--halo-ok)' }}
              initial={{ opacity: 0 }}
              animate={{ opacity: [0, 1, 0] }}
              exit={{ opacity: 0 }}
              transition={{ duration: celebrate.duration * 1.6, times: [0, 0.25, 1] }}
            />
          )}
        </AnimatePresence>

        <div className="absolute inset-x-0 top-[54px]">
          <HubDevice model={local.model} active={active} width={NODE_SIZE.mac.width} />
        </div>
        {low ? (
          <div className="absolute inset-x-3 top-[314px]" title={local.repositoryPath}>
            <h2 className="truncate text-[36px] leading-tight font-semibold tracking-tight">{local.hostName}</h2>
            <p className="num mt-1 text-[28px]">{formatBytes(local.freeBytes, locale)} {t('schematic.mac.free')}</p>
            <div className="mx-auto mt-2 h-3 w-[320px] overflow-hidden rounded-full" style={{ backgroundColor: 'var(--ring-track)' }}>
              <motion.div className="transfer-fill h-full origin-left rounded-full" style={{ scaleX: bar }} />
            </div>
          </div>
        ) : (
          <div className="absolute inset-x-3 top-[314px]" title={local.repositoryPath}>
            <h2 className="truncate text-2xl leading-tight font-semibold tracking-tight">{local.hostName}</h2>
            <p className="mt-1 flex items-center justify-center gap-1.5 text-lg text-fg-2">
              {t('schematic.mac.label')} ·
              <CountUp value={local.versionCount} format={(n) => formatNumber(n, locale)} fromZero />
              {t('schematic.mac.versions', { count: local.versionCount })}
            </p>
            <div className="mx-auto mt-2 w-[320px] text-lg">
              <div className="flex items-center justify-between gap-2">
                <strong>{formatBytes(local.freeBytes, locale)} {t('schematic.mac.free')}</strong>
                <span className="text-fg-2">{t('kpi.of')} {formatBytes(local.totalBytes, locale)}</span>
              </div>
              <div className="mt-2 h-2.5 overflow-hidden rounded-full" style={{ backgroundColor: 'var(--ring-track)' }}>
                <motion.div className="transfer-fill h-full origin-left rounded-full" style={{ scaleX: bar }} />
              </div>
              <div className="mt-2 flex justify-between text-md text-fg-2">
                <span>{t('schematic.mac.arka')} · {formatBytes(local.usedByArkaBytes, locale)}</span>
                {active && <span className="text-[var(--signal)]">{local.activeRuns} {t('schematic.mac.active', { count: local.activeRuns })}</span>}
              </div>
            </div>
          </div>
        )}
        {!local.mounted && (
          <p className="absolute top-0 rounded-sm bg-tint-warn px-2 py-1 text-xs text-warn">{t('schematic.mac.notMounted')}</p>
        )}
      </motion.div>
    </div>
  );
}

export const MacNode = memo(MacNodeImpl);
