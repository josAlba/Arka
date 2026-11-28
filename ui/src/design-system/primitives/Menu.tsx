/** Action menu (Radix dropdown) — "⋯" row actions, with a danger tone. */
import * as RadixMenu from '@radix-ui/react-dropdown-menu';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { cx } from '../cx';
import { quick, reduced as reducedPreset } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface MenuItem {
  key: string;
  label: string;
  icon?: ReactNode;
  onSelect: () => void;
  danger?: boolean;
  disabled?: boolean;
  separatorBefore?: boolean;
}

export function Menu({
  trigger,
  items,
  align = 'end',
  side = 'bottom',
}: {
  trigger: ReactNode;
  items: MenuItem[];
  align?: 'start' | 'end';
  /** Where it opens (above, for a bar at the bottom of the screen). */
  side?: 'top' | 'bottom';
}) {
  const { reduced } = useMotionPreference();
  return (
    <RadixMenu.Root modal={false}>
      <RadixMenu.Trigger asChild>{trigger}</RadixMenu.Trigger>
      <RadixMenu.Portal>
        <RadixMenu.Content align={align} side={side} sideOffset={6} collisionPadding={12} asChild>
          <motion.div
            initial={{ opacity: 0, y: reduced ? 0 : side === 'top' ? 4 : -4, scale: reduced ? 1 : 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            transition={reduced ? reducedPreset : quick}
            className="z-50 min-w-48 rounded-md border border-border-2 bg-bg-1 p-1.5 text-sm shadow-float"
          >
            {items.map((item) => (
              <div key={item.key}>
                {item.separatorBefore && <RadixMenu.Separator className="my-1 h-px bg-border-1" />}
                <RadixMenu.Item
                  disabled={item.disabled}
                  onSelect={item.onSelect}
                  className={cx(
                    'flex h-8 items-center gap-2.5 rounded-sm px-2 outline-none data-[disabled]:opacity-40 data-[highlighted]:bg-hover [&_svg]:shrink-0',
                    item.danger ? 'text-err' : 'text-fg-1 [&_svg]:text-fg-3',
                  )}
                >
                  {item.icon}
                  {item.label}
                </RadixMenu.Item>
              </div>
            ))}
          </motion.div>
        </RadixMenu.Content>
      </RadixMenu.Portal>
    </RadixMenu.Root>
  );
}
