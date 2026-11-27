/**
 * The disk badge of a server node (SDD §14.3): only with `Low` or `Critical` (calm by
 * default), amber or red with the worst case: "4 %" on the node, "4 % libre · /var" in its
 * tooltip and its accessible name (the node is too narrow for the path). It reads the read model
 * (`GetSpaceOverview`) and never measures. A click opens the server panel at its "Espacio".
 */
import { HardDrive } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Tooltip } from '@/design-system/primitives';
import { useSchematicUi } from '@/features/schematic/store';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSpaceSubject } from '@/lib/ipc-alerts';
import { isAlarm, permilleText, worstPath } from '@/lib/space';

function useSpaceBadgeText(serverId: string): { level: 'low' | 'critical'; text: string; short: string } | null {
  const { t } = useTranslation('alerts');
  const locale = useLocale();
  const subject = useSpaceSubject('server', serverId);
  if (!subject || !isAlarm(subject.level)) return null;
  const worst = worstPath(subject);
  if (!worst || !isAlarm(worst.level)) return null;
  const path = worst.path;
  const short = worst.freePermille !== undefined ? permilleText(worst.freePermille, locale) : formatBytes(worst.free ?? 0, locale);
  const text =
    worst.freePermille !== undefined
      ? t('space.badge', { percent: short, path })
      : t('space.badgeFree', { free: short, path });
  return { level: worst.level === 'critical' ? 'critical' : 'low', text, short };
}

export function SpaceBadge({ serverId }: { serverId: string }) {
  const { t } = useTranslation('alerts');
  const select = useSchematicUi((s) => s.select);
  const badge = useSpaceBadgeText(serverId);
  if (!badge) return null;
  const critical = badge.level === 'critical';
  const label = t('space.badgeAria', { level: t(`space.level.${badge.level}`), text: badge.text });
  return (
    <Tooltip content={label}>
      <button
        type="button"
        aria-label={label}
        data-testid={`space-badge-${serverId}`}
        data-level={badge.level}
        className={cx(
          'nodrag inline-flex h-5 shrink-0 items-center gap-1 rounded-[6px] border px-1.5 text-[11px] font-medium transition-colors hover:bg-hover',
          critical ? 'border-err/40 bg-tint-err text-err' : 'border-warn/40 bg-tint-warn text-warn',
        )}
        onClick={(e) => {
          e.stopPropagation();
          select({ kind: 'server', serverId, origin: null });
        }}
      >
        <HardDrive size={11} aria-hidden className="shrink-0" />
        {/* The node is narrow: the value here, the whole "2,6 % libre · /var/www" in the tooltip. */}
        <span className="num whitespace-nowrap">{badge.short}</span>
      </button>
    </Tooltip>
  );
}
