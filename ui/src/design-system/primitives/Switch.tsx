import * as RadixSwitch from '@radix-ui/react-switch';
import { motion } from 'motion/react';
import { spring, reduced as reducedPreset } from '../motion';
import { useMotionPreference } from '../useMotionPreference';

export interface SwitchProps {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
}

export function Switch({ checked, onCheckedChange, label, disabled }: SwitchProps) {
  const { reduced } = useMotionPreference();
  return (
    <RadixSwitch.Root
      checked={checked}
      onCheckedChange={onCheckedChange}
      aria-label={label}
      disabled={disabled}
      onClick={(e) => e.stopPropagation()}
      className="nodrag relative inline-flex h-[18px] w-[30px] shrink-0 items-center rounded-full border border-border-2 transition-colors duration-150 data-[state=checked]:border-transparent data-[state=checked]:bg-accent data-[state=unchecked]:bg-hover disabled:opacity-40"
    >
      <RadixSwitch.Thumb asChild>
        <motion.span
          layout
          transition={reduced ? reducedPreset : spring.snappy}
          className="block size-3 rounded-full bg-bg-1 shadow-sm ring-1 ring-border-2 data-[state=checked]:bg-accent-fg data-[state=checked]:ring-0 dark:bg-fg-1 dark:ring-0"
          style={{ marginLeft: checked ? 14 : 2 }}
        />
      </RadixSwitch.Thumb>
    </RadixSwitch.Root>
  );
}
