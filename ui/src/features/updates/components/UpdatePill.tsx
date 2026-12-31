/**
 * The notice of the top bar (SDD §16.3): only while there is a newer version, with icon and
 * text. It opens Ajustes → Actualizaciones, where the user decides.
 */
import { CircleArrowUp, LoaderCircle } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useUpdateStatus } from '@/lib/ipc-updates';
import { updateNotice } from '../model';
import { openUpdates } from '../store';
import { useNoticeText } from '../useNoticeText';

export function UpdatePill() {
  const { t } = useTranslation('updates');
  const { reduced } = useMotionPreference();
  const notice = updateNotice(useUpdateStatus().data);
  const textOf = useNoticeText();
  const text = notice ? textOf(notice) : '';
  return (
    <AnimatePresence initial={false}>
      {notice && (
        <motion.button
          key="update"
          type="button"
          data-testid="update-pill"
          onClick={openUpdates}
          aria-label={t('pill.open', { text })}
          title={text}
          initial={{ opacity: 0, y: reduced ? 0 : -4 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0 }}
          transition={reduced ? reducedPreset : quick}
          className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full bg-tint-ok px-3 text-xs font-medium whitespace-nowrap text-ok transition-colors hover:bg-hover"
        >
          {notice.key === 'available' ? <CircleArrowUp size={14} aria-hidden /> : <LoaderCircle size={14} className="loop-spin" aria-hidden />}
          {notice.key === 'available' ? (
            <>
              <span className="tnum max-xl:hidden">{text}</span>
              <span className="tnum xl:hidden">{t('pill.short', { version: notice.version })}</span>
            </>
          ) : (
            <span className="tnum">{text}</span>
          )}
        </motion.button>
      )}
    </AnimatePresence>
  );
}
