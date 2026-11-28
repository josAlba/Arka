/**
 * "Probar acceso": this Mac ↔ the server. While the handshake runs, dots go to
 * the server and come back (`handshake` preset). Then the line settles: solid
 * green with ✓, or cut with ✕. Reduced motion: no dots, a static dashed line.
 */
import { Check, Laptop, Server, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import type { CSSProperties } from 'react';
import { useTranslation } from 'react-i18next';
import { handshake, reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import '../servers.css';

export type HandshakeState = 'idle' | 'testing' | 'ok' | 'error';

export function HandshakeStrip({ state, serverName }: { state: HandshakeState; serverName: string }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const lineColor =
    state === 'ok' ? 'var(--line-active)' : state === 'error' ? 'var(--line-err)' : 'var(--line-off)';
  const period = { ['--srv-period' as string]: `${handshake.periodS}s` } as CSSProperties; // custom property only

  return (
    <div className="flex items-center gap-3" aria-hidden>
      <Endpoint icon={<Laptop size={15} />} label={t('servers.test.mac')} />
      <div className="relative h-6 flex-1">
        {/* The line: dashed while waiting, solid once answered (cut on error). */}
        <svg className="absolute inset-0 h-full w-full overflow-visible" preserveAspectRatio="none" viewBox="0 0 100 24">
          {state === 'error' ? (
            <>
              <line x1="0" y1="12" x2="42" y2="12" stroke={lineColor} strokeWidth={2} vectorEffect="non-scaling-stroke" />
              <line x1="58" y1="12" x2="100" y2="12" stroke={lineColor} strokeWidth={2} vectorEffect="non-scaling-stroke" />
            </>
          ) : (
            <line
              x1="0"
              y1="12"
              x2="100"
              y2="12"
              stroke={lineColor}
              strokeWidth={2}
              strokeDasharray={state === 'ok' ? undefined : '3 5'}
              vectorEffect="non-scaling-stroke"
              style={{ transition: 'stroke var(--motion-crossfade, 0.4s) ease-in-out' }}
            />
          )}
        </svg>
        {state === 'testing' && !reduced && (
          <div className="absolute inset-x-0 top-1/2 h-0 -translate-y-px" style={period}>
            {Array.from({ length: handshake.dots }, (_, i) => (
              <span key={`o${i}`} className="srv-hs-lane srv-hs-out" style={{ animationDelay: `${i * handshake.staggerS}s` }}>
                <span className="absolute -top-1 -left-1 size-2 rounded-full bg-accent shadow-[0_0_10px_var(--line-active-glow)]" />
              </span>
            ))}
            {Array.from({ length: handshake.dots }, (_, i) => (
              <span key={`b${i}`} className="srv-hs-lane srv-hs-back" style={{ animationDelay: `${i * handshake.staggerS}s` }}>
                <span className="absolute -top-1 -left-1 size-2 rounded-full bg-info" />
              </span>
            ))}
          </div>
        )}
        <AnimatePresence>
          {(state === 'ok' || state === 'error') && (
            <motion.span
              key={state}
              className="absolute top-1/2 left-1/2 grid size-6 -translate-x-1/2 -translate-y-1/2 place-items-center rounded-full border bg-bg-1"
              style={{ borderColor: lineColor, color: lineColor }}
              initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.4 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : spring.snappy}
            >
              {state === 'ok' ? <Check size={13} strokeWidth={2.5} /> : <X size={13} strokeWidth={2.5} />}
            </motion.span>
          )}
        </AnimatePresence>
      </div>
      <Endpoint icon={<Server size={15} />} label={serverName} />
    </div>
  );
}

function Endpoint({ icon, label }: { icon: React.ReactNode; label: string }) {
  return (
    <span className="flex max-w-36 min-w-0 items-center gap-2 rounded-sm border border-border-1 bg-bg-2 px-2 py-1 text-xs text-fg-2">
      <span className="shrink-0 text-fg-3">{icon}</span>
      <span className="truncate">{label}</span>
    </span>
  );
}
