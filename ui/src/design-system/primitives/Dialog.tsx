/**
 * Modal dialog (Radix) with the app's motion: scrim fade + content spring
 * (`spring.soft`), a short fade with reduced motion. Focus is trapped and
 * restored by Radix; Esc closes.
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '../cx';
import { quick, reduced as reducedPreset, spring } from '../motion';
import { useMotionPreference } from '../useMotionPreference';
import { IconButton } from './IconButton';

export type DialogSize = 'sm' | 'md' | 'lg' | 'xl' | 'sheet';

const WIDTH: Record<DialogSize, string> = {
  sm: 'w-[420px]',
  md: 'w-[560px]',
  lg: 'w-[720px]',
  xl: 'w-[min(1040px,calc(100vw-64px))]',
  sheet: 'w-[min(1180px,calc(100vw-48px))] h-[min(820px,calc(100vh-48px))]',
};

export interface DialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  /** Visually hide the header (title stays for screen readers). */
  bareHeader?: boolean;
  icon?: ReactNode;
  size?: DialogSize;
  children?: ReactNode;
  footer?: ReactNode;
  className?: string;
  /** Prevent closing by clicking the scrim (forms with unsaved changes). */
  modalLock?: boolean;
}

export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  bareHeader = false,
  icon,
  size = 'md',
  children,
  footer,
  className,
  modalLock = false,
}: DialogProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  return (
    <RadixDialog.Root open={open} onOpenChange={onOpenChange}>
      <AnimatePresence>
        {open && (
          <RadixDialog.Portal forceMount>
            <RadixDialog.Overlay asChild forceMount>
              <motion.div
                className="fixed inset-0 z-50 bg-[var(--scrim)] backdrop-blur-[2px]"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={reduced ? reducedPreset : quick}
              />
            </RadixDialog.Overlay>
            <div className="pointer-events-none fixed inset-0 z-50 grid place-items-center p-6">
              <RadixDialog.Content
                asChild
                forceMount
                onPointerDownOutside={modalLock ? (e) => e.preventDefault() : undefined}
                onOpenAutoFocus={(e) => {
                  // Prefer the control marked `data-autofocus` (e.g. a confirmation's
                  // safe action) over the close button Radix would pick first.
                  const target = (e.currentTarget as HTMLElement | null)?.querySelector<HTMLElement>('[data-autofocus]');
                  if (target) {
                    e.preventDefault();
                    target.focus();
                  }
                }}
                {...(description ? {} : { 'aria-describedby': undefined })}
              >
                <motion.div
                  className={cx(
                    'pointer-events-auto flex max-h-[calc(100vh-48px)] flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none',
                    WIDTH[size],
                    className,
                  )}
                  initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97, y: 10 }}
                  animate={{ opacity: 1, scale: 1, y: 0 }}
                  exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 4 }}
                  transition={reduced ? reducedPreset : spring.soft}
                >
                  {bareHeader ? (
                    <>
                      <RadixDialog.Title className="sr-only">{title}</RadixDialog.Title>
                      {description && <RadixDialog.Description className="sr-only">{description}</RadixDialog.Description>}
                    </>
                  ) : (
                    <header className="flex shrink-0 items-start gap-3 px-6 pt-5 pb-4">
                      {icon && <span className="mt-0.5 grid size-9 shrink-0 place-items-center rounded-md bg-hover text-fg-2">{icon}</span>}
                      <div className="min-w-0 flex-1">
                        <RadixDialog.Title className="text-lg font-semibold tracking-[-0.01em] text-fg-1">{title}</RadixDialog.Title>
                        {description && (
                          <RadixDialog.Description className="mt-1 text-sm leading-relaxed text-fg-2">{description}</RadixDialog.Description>
                        )}
                      </div>
                      <RadixDialog.Close asChild>
                        <IconButton label={t('common.close')} icon={<X size={16} />} tooltip={false} className="-mt-1 -mr-2" />
                      </RadixDialog.Close>
                    </header>
                  )}
                  {children && <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-6 pb-5">{children}</div>}
                  {footer && (
                    <footer className="flex shrink-0 items-center justify-end gap-2 border-t border-border-1 px-6 py-4">{footer}</footer>
                  )}
                </motion.div>
              </RadixDialog.Content>
            </div>
          </RadixDialog.Portal>
        )}
      </AnimatePresence>
    </RadixDialog.Root>
  );
}

export const DialogClose = RadixDialog.Close;
