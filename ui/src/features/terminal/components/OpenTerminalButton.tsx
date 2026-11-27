/**
 * "Abrir terminal" (SDD §14.11): opens a tab with a shell on the server, optionally in a
 * folder. Disabled — with the reason in its tooltip — when the server cannot open one.
 */
import { SquareTerminal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useTerminalAvailability } from '../hooks/useTerminalTargets';
import { reasonKey } from '../model/availability';
import { openTerminal } from '../session';

export interface OpenTerminalButtonProps {
  serverId: string;
  serverName?: string;
  /** Folder to open the shell in (absolute). */
  cwd?: string | null;
  /** `icon`: a square icon button (cards); `button`: icon and text. */
  variant?: 'icon' | 'button';
  size?: 'sm' | 'md';
  className?: string;
  /** After opening (close a menu, a panel…). */
  onOpened?: () => void;
}

export function OpenTerminalButton({ serverId, serverName, cwd, variant = 'button', size = 'sm', className, onOpened }: OpenTerminalButtonProps) {
  const { t } = useTranslation('terminal');
  const availability = useTerminalAvailability(serverId);
  const reason = reasonKey(availability);
  const label = cwd ? t('openIn', { path: cwd }) : serverName ? t('openOn', { name: serverName }) : t('open');
  const open = () => {
    openTerminal({ serverId, cwd: cwd ?? null, ...(serverName ? { serverName } : {}) });
    onOpened?.();
  };
  const icon = <SquareTerminal size={size === 'sm' ? 14 : 16} aria-hidden />;
  if (reason) {
    // A disabled button gets no pointer events: the tooltip goes on a wrapper.
    return (
      <Tooltip content={t(reason)}>
        <span tabIndex={0} aria-label={`${label}: ${t(reason)}`} className="inline-flex" data-testid="open-terminal-disabled">
          {variant === 'icon' ? (
            <Button square size={size} variant="ghost" icon={icon} disabled aria-hidden tabIndex={-1} className={className} />
          ) : (
            <Button size={size} icon={icon} disabled aria-hidden tabIndex={-1} className={className}>
              {t('open')}
            </Button>
          )}
        </span>
      </Tooltip>
    );
  }
  return variant === 'icon' ? (
    <IconButton label={label} icon={icon} size={size} onClick={open} className={className} />
  ) : (
    <Tooltip content={label}>
      <Button size={size} icon={icon} onClick={open} className={className}>
        {t('open')}
      </Button>
    </Tooltip>
  );
}
