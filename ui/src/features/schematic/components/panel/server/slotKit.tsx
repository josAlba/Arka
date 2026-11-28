/**
 * Building blocks of the server panel slots (see `slots.ts`): the context every slot
 * receives and the section / action components that keep the panel consistent.
 */
import { motion } from 'motion/react';
import { useContext, type ComponentType, type ReactNode } from 'react';
import { ServerSectionChrome } from './chrome';
import { DetailSection } from '@/shell/DetailView';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Button, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ResourceNodeDto, ServerDto, ServerNodeDto } from '@/lib/contracts';

/** What every slot receives. */
export interface ServerPanelContext {
  serverId: string;
  /** From the schematic read model (always there, live: health, accesses, identity). */
  node: ServerNodeDto;
  /** `GetServer` (access configurations, ports, users); `undefined` while it loads. */
  server: ServerDto | undefined;
  /** The tasks of the server, as the schematic draws them. */
  resources: ResourceNodeDto[];
  /** Closes the panel (call it before opening a full-screen view). */
  close: () => void;
}

export interface ServerPanelSlotProps {
  ctx: ServerPanelContext;
}

export interface ServerPanelSlot {
  /** Stable id (`files`, `terminal`, `repositories`…), also the React key. */
  id: string;
  /** Ascending; leave gaps of 10. */
  order: number;
  Component: ComponentType<ServerPanelSlotProps>;
}


/** A section of the panel, with the same entrance as the fixed ones. */
export function ServerPanelSection({
  title,
  index = 4,
  aside,
  children,
  testId,
}: {
  title: string;
  /** Position for the staggered entrance (the fixed sections use 0–2). */
  index?: number;
  aside?: ReactNode;
  children: ReactNode;
  testId?: string;
}) {
  const { reduced } = useMotionPreference();
  const chrome = useContext(ServerSectionChrome);
  if (chrome === 'card') {
    return (
      <DetailSection title={title} index={index} {...(aside ? { aside } : {})} {...(testId ? { testId } : {})}>
        {children}
      </DetailSection>
    );
  }
  return (
    <motion.section
      data-testid={testId}
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: 0.16 + Math.min(index, stagger.listMax) * stagger.list }}
      className="border-b border-border-1 px-5 py-4 last:border-b-0"
    >
      <div className="mb-3 flex items-baseline justify-between gap-2">
        <h3 className="text-sm font-semibold text-fg-1">{title}</h3>
        {aside}
      </div>
      {children}
    </motion.section>
  );
}

/** A footer button. `disabledReason` turns it off and explains why in a tooltip. */
export function ServerPanelAction({
  icon,
  label,
  onClick,
  disabledReason,
  primary = false,
}: {
  icon: ReactNode;
  label: string;
  onClick: () => void;
  disabledReason?: string | null | undefined;
  primary?: boolean;
}) {
  const button = (
    <Button
      size="sm"
      variant={primary ? 'primary' : 'secondary'}
      icon={icon}
      disabled={Boolean(disabledReason)}
      onClick={onClick}
      aria-description={disabledReason ?? undefined}
    >
      {label}
    </Button>
  );
  if (!disabledReason) return button;
  return (
    <Tooltip content={disabledReason}>
      {/* A disabled button gets no pointer events: the wrapper keeps the tooltip. */}
      <span tabIndex={0} className="inline-flex">
        {button}
      </span>
    </Tooltip>
  );
}
