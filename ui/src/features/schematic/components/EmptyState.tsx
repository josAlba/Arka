/** First use: only the Mac (with a halo) and an invitation to connect a server. */
import { Plus } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSchematicUi } from '../store';

export function EmptyState() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const open = useSchematicUi((s) => s.setAddServerOpen);
  return (
    <motion.div
      initial={{ opacity: 0, x: reduced ? 0 : -16 }}
      animate={{ opacity: 1, x: 0 }}
      transition={reduced ? reducedPreset : { ...spring.soft, delay: 0.35 }}
      className="pointer-events-auto absolute top-1/2 left-[max(6vw,48px)] z-10 w-[min(380px,34vw)] -translate-y-1/2"
    >
      <h2 className="text-[28px] leading-tight font-semibold tracking-[-0.03em] text-fg-1">{t('schematic.empty.title')}</h2>
      <p className="mt-3 text-md leading-relaxed text-fg-2">{t('schematic.empty.body')}</p>
      <Button variant="primary" className="mt-6" icon={<Plus size={15} aria-hidden />} onClick={() => open(true)}>
        {t('schematic.empty.cta')}
      </Button>
    </motion.div>
  );
}
