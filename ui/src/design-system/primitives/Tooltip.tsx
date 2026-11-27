import * as RadixTooltip from '@radix-ui/react-tooltip';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { quick, reduced as reducedPreset } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export const TooltipProvider = RadixTooltip.Provider;

export interface TooltipProps {
  content: ReactNode;
  children: ReactNode;
  side?: 'top' | 'right' | 'bottom' | 'left';
  delay?: number;
  disabled?: boolean;
}

export function Tooltip({ content, children, side = 'top', delay = 350, disabled }: TooltipProps) {
  const { reduced } = useMotionPreference();
  if (disabled) return <>{children}</>;
  return (
    <RadixTooltip.Root delayDuration={delay}>
      <RadixTooltip.Trigger asChild>{children}</RadixTooltip.Trigger>
      <RadixTooltip.Portal>
        <RadixTooltip.Content side={side} sideOffset={8} collisionPadding={12} asChild>
          <motion.div
            initial={{ opacity: 0, y: side === 'top' ? 4 : side === 'bottom' ? -4 : 0, scale: 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            transition={reduced ? reducedPreset : quick}
            className="z-50 max-w-72 rounded-sm border border-border-2 bg-bg-1 px-2.5 py-1.5 text-xs text-fg-1 shadow-float"
          >
            {content}
          </motion.div>
        </RadixTooltip.Content>
      </RadixTooltip.Portal>
    </RadixTooltip.Root>
  );
}
