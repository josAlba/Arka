import type { Health } from '@/lib/contracts';

const COLOR: Record<Health, string> = {
  online: 'var(--line-active)',
  degraded: 'var(--line-warn)',
  offline: 'var(--line-err)',
  unknown: 'var(--fg-3)',
};

/** Health dot with the `ambient` heartbeat while the server is online. */
export function HealthDot({ health, label }: { health: Health; label: string }) {
  const color = COLOR[health];
  return (
    <span role="img" aria-label={label} className="relative inline-grid size-2.5 shrink-0 place-items-center">
      {health === 'online' && <span className="loop-ambient absolute inset-0 rounded-full" style={{ background: color }} />}
      <span
        className="relative size-2 rounded-full"
        style={
          health === 'unknown'
            ? { boxShadow: `inset 0 0 0 1.5px ${color}` }
            : { background: color }
        }
      />
    </span>
  );
}
