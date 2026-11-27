/**
 * The container badge of a server node in the schematic (SDD §14.3): "🐳 11/12" — running
 * of total from the last known inventory; amber or red with problems, grey with
 * monitoring off. It reads the read model and never opens a connection. A click opens the
 * Containers tab centred on the server.
 */
import { Container } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Tooltip } from '@/design-system/primitives';
import { navigate } from '@/app/router';
import { useContainerMap } from '@/lib/ipc-containers';
import { useContainersUi } from '../store';

export function ContainerBadge({ serverId }: { serverId: string }) {
  const { t } = useTranslation('containers');
  const { data } = useContainerMap();
  const focus = useContainersUi((s) => s.focusServer);
  const server = data?.servers.find((s) => s.id === serverId);
  if (!server) return null;
  const failed = data?.containers.some((c) => c.serverId === serverId && c.status === 'failed') ?? false;
  const off = server.monitoring === 'off' || data?.paused === true;
  const tone = off ? 'text-fg-3 border-border-1' : failed ? 'text-err border-err/40 bg-tint-err' : server.problemCount > 0 ? 'text-warn border-warn/40 bg-tint-warn' : 'text-fg-2 border-border-1';
  const label = [
    t('badge.label', { running: server.runningCount, total: server.containerCount }),
    server.problemCount > 0 && !off ? t('badge.problems', { count: server.problemCount }) : null,
    off ? t('badge.off') : null,
  ]
    .filter(Boolean)
    .join(' · ');
  return (
    <Tooltip content={`${label} · ${t('badge.open')}`}>
      <button
        type="button"
        aria-label={`${label}. ${t('badge.open')}`}
        data-testid={`container-badge-${server.name}`}
        className={cx('nodrag inline-flex h-5 shrink-0 items-center gap-1 rounded-[6px] border px-1.5 text-[11px] font-medium transition-colors hover:bg-hover', tone)}
        onClick={(e) => {
          e.stopPropagation();
          focus(serverId);
          navigate('containers');
        }}
      >
        <Container size={11} aria-hidden />
        <span className="num">
          {server.runningCount}/{server.containerCount}
        </span>
      </button>
    </Tooltip>
  );
}
