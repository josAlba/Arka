/** Toasts with spring physics (SDD §14.6), bottom-right above the dock. */
import { useQueryClient } from '@tanstack/react-query';
import { CircleCheck, CircleX, Info, TriangleAlert, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { TONE_COLOR } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { SchematicDto } from '@/lib/contracts';
import { queryKeys } from '@/lib/ipc';
import { useLiveStore } from '@/lib/live-store';
import { useToasts } from './toasts';

const ICON = { ok: CircleCheck, err: CircleX, warn: TriangleAlert, info: Info, off: Info, neutral: Info } as const;

export function Toaster() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const toasts = useToasts((s) => s.toasts);
  const dismiss = useToasts((s) => s.dismiss);
  useRunFailureToasts();

  return (
    <ol
      data-toaster
      aria-live="polite"
      className="pointer-events-none fixed right-4 z-50 flex w-80 flex-col gap-2"
      style={{ bottom: 'calc(var(--dock-h, 0px) + var(--term-h, 0px) + 16px)' }}
    >
      <AnimatePresence initial={false}>
        {toasts.map((toast) => {
          const Icon = ICON[toast.tone];
          return (
            <motion.li
              key={toast.id}
              layout={!reduced}
              initial={reduced ? { opacity: 0 } : { opacity: 0, y: 16, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={reduced ? { opacity: 0 } : { opacity: 0, x: 40 }}
              transition={reduced ? reducedPreset : spring.snappy}
              className="pointer-events-auto flex items-start gap-2.5 rounded-md border border-border-2 bg-bg-1 px-3 py-2.5 text-sm shadow-float"
            >
              <Icon size={16} className="mt-0.5 shrink-0" style={{ color: TONE_COLOR[toast.tone] }} aria-hidden />
              <span className="flex-1 text-fg-1">{toast.text}</span>
              {toast.action && (
                <button
                  type="button"
                  onClick={() => {
                    toast.action?.run();
                    dismiss(toast.id);
                  }}
                  className="shrink-0 rounded px-1.5 text-xs font-medium text-info hover:bg-hover"
                >
                  {toast.action.label}
                </button>
              )}
              <button
                type="button"
                aria-label={t('toast.dismiss')}
                onClick={() => dismiss(toast.id)}
                className="grid size-5 place-items-center rounded text-fg-3 hover:text-fg-1"
              >
                <X size={13} aria-hidden />
              </button>
            </motion.li>
          );
        })}
      </AnimatePresence>
    </ol>
  );
}

/** A failed copy is worth an interruption; successes speak through the Mac's wave. */
function useRunFailureToasts() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const push = useToasts((s) => s.push);
  const failure = useLiveStore((s) => s.lastFailure);
  useEffect(() => {
    if (!failure) return;
    const dto = queryClient.getQueryData<SchematicDto>(queryKeys.schematic);
    const title = dto?.resources.find((r) => r.id === failure.planId)?.title ?? failure.planId;
    push({ tone: 'err', text: t('toast.failed', { title }) });
  }, [failure, queryClient, push, t]);
}
