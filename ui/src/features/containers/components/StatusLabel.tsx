/** Icon + text of a container status (never colour alone). */
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { ContainerStatus } from '@/lib/contracts-containers';
import { STATUS_META, TONE_TEXT } from '../model/status';

export function StatusLabel({ status, size = 12, className, children }: { status: ContainerStatus; size?: number; className?: string; children?: React.ReactNode }) {
  const { t } = useTranslation('containers');
  const meta = STATUS_META[status];
  const Icon = meta.icon;
  return (
    <span className={cx('inline-flex min-w-0 items-center gap-1.5', TONE_TEXT[meta.tone], className)}>
      <Icon size={size} aria-hidden className={cx('shrink-0', status === 'starting' && 'loop-spin')} />
      <span className="truncate">{children ?? t(`status.${status}`)}</span>
    </span>
  );
}

/** The live dot of a running container (`ambient` heartbeat; still with reduced motion). */
export function LiveDot({ status }: { status: ContainerStatus }) {
  const tone = STATUS_META[status].tone;
  const color = tone === 'ok' ? 'var(--line-active)' : tone === 'warn' ? 'var(--line-warn)' : tone === 'err' ? 'var(--line-err)' : 'var(--line-off)';
  return (
    <span className="relative inline-grid size-2 shrink-0 place-items-center" aria-hidden>
      {status === 'running' && <span className="loop-ambient absolute inset-0 rounded-full" style={{ background: color }} />}
      <span className="relative size-2 rounded-full" style={{ background: color }} />
    </span>
  );
}
