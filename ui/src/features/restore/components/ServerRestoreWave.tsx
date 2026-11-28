/**
 * When a restore finishes with something restored, the SERVER node celebrates (SDD §14.9; not
 * the Mac, as after a copy): a wave in the server's identity colour leaves the card (`celebrate`).
 * Signals older than the node are ignored, so remounts do not replay them. Nothing with reduced
 * motion (the dock and the toast already say it).
 */
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useState } from 'react';
import type { IdentityTones } from '@/design-system/identity';
import { celebrate } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useRestoreLive } from '@/lib/restore-live';

const SHOW_MS = 1_400;

export function ServerRestoreWave({ serverId, tones }: { serverId: string; tones: IdentityTones }) {
  const { reduced } = useMotionPreference();
  const signal = useRestoreLive((s) => s.lastFinished);
  const [mountedAt] = useState(() => Date.now());
  const [expired, setExpired] = useState<number | null>(null);
  const matched = signal !== null && signal.at >= mountedAt && signal.serverIds.includes(serverId);

  useEffect(() => {
    if (!matched || !signal) return;
    const id = setTimeout(() => setExpired(signal.seq), SHOW_MS);
    return () => clearTimeout(id);
  }, [signal, matched]);

  const seq = matched && signal && expired !== signal.seq ? signal.seq : null;
  return (
    <AnimatePresence>
      {seq !== null && !reduced && (
        <motion.span key={seq} aria-hidden className="pointer-events-none absolute inset-0" data-restore-wave={serverId} initial={{ opacity: 1 }} exit={{ opacity: 0 }}>
          <motion.span
            className="absolute inset-0 rounded-node"
            style={{ boxShadow: `0 0 0 1.5px ${tones.vivid}, 0 0 36px -4px ${tones.glow}` }}
            initial={{ opacity: 0 }}
            animate={{ opacity: [0, 1, 0] }}
            transition={{ duration: celebrate.duration * 2, times: [0, 0.25, 1] }}
          />
          {[0, 0.18].map((delay) => (
            <motion.span
              key={delay}
              className="absolute inset-0 rounded-node border-2"
              style={{ borderColor: tones.vivid }}
              initial={{ scale: 1, opacity: 0.7 }}
              animate={{ scale: 1 + (celebrate.waveScale - 1) * 0.35, opacity: 0 }}
              transition={{ ...celebrate.wave, duration: celebrate.wave.duration * 1.4, delay }}
            />
          ))}
        </motion.span>
      )}
    </AnimatePresence>
  );
}
