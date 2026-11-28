/**
 * "Este Mac" — the hub every line converges on: real host name, model
 * silhouette, space ring (Arka / others / free), versions and active copies.
 * When a copy finishes, a green wave (`celebrate`) and a count-up.
 */
import { Handle, Position, type Node, type NodeProps } from '@xyflow/react';
import { AnimatePresence, motion, useSpring } from 'motion/react';
import { memo, useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { celebrate, progressSpring, reduced as reducedPreset, spring } from '@/design-system/motion';
import { CountUp } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatBytes, formatNumber, splitBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { NODE_SIZE, type MacNodeData } from '../../model/graph';
import { useOnRoute } from '../../hooks/useOnRoute';
import { useCelebration } from '../../hooks/useRunSignals';
import { useLowDetail } from '../../hooks/useLowDetail';
import { MacSilhouette } from '../MacSilhouette';

export type MacFlowNode = Node<MacNodeData, 'mac'>;

const RING = 188;
const RING_STROKE = 11;

function MacNodeImpl({ data }: NodeProps<MacFlowNode>) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const { local, empty } = data;
  const lit = useOnRoute({ isMac: true });
  const celebration = useCelebration(null, 900);
  const free = splitBytes(local.freeBytes, locale);
  const otherBytes = Math.max(0, local.totalBytes - local.freeBytes - local.usedByArkaBytes);
  const active = local.activeRuns > 0;
  const low = useLowDetail();

  return (
    <div
      style={{ width: NODE_SIZE.mac.width, height: NODE_SIZE.mac.height, opacity: lit ? 1 : 0.3 }}
      className="transition-opacity duration-150"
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
        className="node-card relative flex h-full w-full flex-col rounded-[20px] border border-border-2 bg-bg-2 shadow-float"
      >
        {/* Celebrate: a brief green halo on the whole card. */}
        <AnimatePresence>
          {celebration !== null && !reduced && (
            <motion.span
              key={celebration}
              aria-hidden
              className="pointer-events-none absolute -inset-px rounded-[20px]"
              style={{ boxShadow: '0 0 0 1.5px var(--line-active), 0 0 36px -4px var(--halo-ok)' }}
              initial={{ opacity: 0 }}
              animate={{ opacity: [0, 1, 0] }}
              exit={{ opacity: 0 }}
              transition={{ duration: celebrate.duration * 1.6, times: [0, 0.25, 1] }}
            />
          )}
        </AnimatePresence>

        {low ? (
          <div className="flex h-full flex-col items-center justify-center gap-6 px-6 text-center">
            <MacSilhouette model={local.model} active={active} width={220} />
            <span className="num text-[64px] leading-none font-semibold tracking-[-0.04em]">
              {formatBytes(local.freeBytes, locale)}
            </span>
            <span className="text-[30px] text-fg-2">{t('schematic.mac.free')}</span>
          </div>
        ) : (
        <>
        <header className="flex items-center gap-3 px-5 pt-5">
          <MacSilhouette model={local.model} active={active} width={84} />
          <div className="min-w-0">
            <p className="text-xs text-fg-3">{t('schematic.mac.label')}</p>
            <h2 className="truncate text-[17px] font-semibold tracking-[-0.01em] text-fg-1" title={local.hostName}>
              {local.hostName}
            </h2>
            <p className="num truncate text-[11px] text-fg-3" title={local.repositoryPath}>
              {local.repositoryPath}
            </p>
          </div>
        </header>

        <div className="relative mt-4 grid place-items-center">
          <SpaceRing total={local.totalBytes} arka={local.usedByArkaBytes} other={otherBytes} reduced={reduced} />
          <AnimatePresence>
            {celebration !== null && !reduced && (
              <motion.span
                key={celebration}
                aria-hidden
                className="pointer-events-none absolute rounded-full border-2 border-ok"
                style={{ width: RING, height: RING }}
                initial={{ scale: 1, opacity: 0.6 }}
                animate={{ scale: celebrate.waveScale, opacity: 0 }}
                exit={{ opacity: 0 }}
                transition={celebrate.wave}
              />
            )}
          </AnimatePresence>
          <div className="absolute inset-0 grid place-items-center">
            <div className="flex flex-col items-center">
              <span className="num flex items-baseline gap-1 text-fg-1">
                <CountUp
                  value={free.value}
                  format={(n) => formatNumber(n, locale, free.digits === 0 ? 0 : 1)}
                  fromZero
                  className="text-[32px] font-semibold tracking-[-0.03em]"
                />
                <span className="text-sm text-fg-2">{free.unit}</span>
              </span>
              <span className="text-xs text-fg-3">{t('schematic.mac.free')}</span>
            </div>
          </div>
        </div>

        <ul className="mt-3 flex justify-center gap-4 text-[11px] text-fg-3">
          <Legend color="var(--accent)" label={t('schematic.mac.arka')} value={formatBytes(local.usedByArkaBytes, locale)} />
          <Legend color="var(--ring-other)" label={t('schematic.mac.other')} value={formatBytes(otherBytes, locale)} />
          <Legend color="var(--ring-track)" label={t('schematic.mac.freeLegend')} outline />
        </ul>

        <div className="mx-5 mt-auto grid grid-cols-2 border-t border-border-1 py-4">
          <div className="flex flex-col">
            <CountUp
              value={local.versionCount}
              format={(n) => formatNumber(n, locale)}
              fromZero
              className="num text-xl font-semibold tracking-[-0.02em] text-fg-1"
            />
            <span className="text-xs text-fg-3">{t('schematic.mac.versions', { count: local.versionCount })}</span>
          </div>
          <div className="flex flex-col border-l border-border-1 pl-4">
            <span className="num flex items-center gap-2 text-xl font-semibold tracking-[-0.02em]">
              <span className={active ? 'text-ok' : 'text-fg-1'}>{local.activeRuns}</span>
            </span>
            <span className="text-xs text-fg-3">
              {active ? t('schematic.mac.active', { count: local.activeRuns }) : t('schematic.mac.idle')}
            </span>
          </div>
        </div>
        </>
        )}
        {!local.mounted && (
          <p className="mx-5 mb-4 rounded-sm bg-tint-warn px-2 py-1 text-xs text-warn">{t('schematic.mac.notMounted')}</p>
        )}
      </motion.div>
    </div>
  );
}

function Legend({ color, label, value, outline }: { color: string; label: string; value?: string; outline?: boolean }) {
  return (
    <li className="flex items-center gap-1.5">
      <span
        aria-hidden
        className="size-2 rounded-full"
        style={outline ? { boxShadow: `inset 0 0 0 1.5px var(--border-2)` } : { background: color }}
      />
      <span>{label}</span>
      {value && <span className="num text-fg-2">{value}</span>}
    </li>
  );
}

function SpaceRing({ total, arka, other, reduced }: { total: number; arka: number; other: number; reduced: boolean }) {
  const fa = total > 0 ? arka / total : 0;
  const fo = total > 0 ? other / total : 0;
  const arkaLen = useSpring(reduced ? fa : 0, progressSpring);
  const otherLen = useSpring(reduced ? fo : 0, progressSpring);
  const otherOffset = useSpring(reduced ? fa : 0, progressSpring);
  useEffect(() => {
    const set = (mv: typeof arkaLen, v: number) => (reduced ? mv.jump(v) : mv.set(v));
    set(arkaLen, fa);
    set(otherLen, fo);
    set(otherOffset, fa);
  }, [fa, fo, reduced, arkaLen, otherLen, otherOffset]);

  const r = (RING - RING_STROKE) / 2;
  const c = RING / 2;
  // A hair of gap between segments keeps them legible.
  return (
    <svg width={RING} height={RING} className="-rotate-90" aria-hidden>
      <circle cx={c} cy={c} r={r} stroke="var(--ring-track)" strokeWidth={RING_STROKE} fill="none" />
      <motion.circle
        cx={c}
        cy={c}
        r={r}
        stroke="var(--ring-other)"
        strokeWidth={RING_STROKE}
        fill="none"
        style={{ pathLength: otherLen, pathOffset: otherOffset }}
      />
      <motion.circle
        cx={c}
        cy={c}
        r={r}
        stroke="var(--accent)"
        strokeWidth={RING_STROKE}
        strokeLinecap="round"
        fill="none"
        style={{ pathLength: arkaLen, opacity: fa > 0 ? 1 : 0 }}
      />
    </svg>
  );
}

export const MacNode = memo(MacNodeImpl);
