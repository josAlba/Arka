import type { IdentityDto, LineState } from '@/lib/contracts';
import { IdentityMark } from '@/shell/IdentityMark';
import { StateIcon } from '../StateIcon';

/**
 * Semantic-zoom content: identity, name and state, big enough to read from far away. The
 * avatar carries the problem badge (✕ ⚠ ⦸); a copy in progress spins in its identity colour.
 */
export function LowDetail({
  title,
  state,
  identity,
  kind = 'server',
  mono = false,
}: {
  title: string;
  state: LineState;
  identity?: Pick<IdentityDto, 'hue' | 'icon'> | undefined;
  kind?: 'server' | 'group';
  mono?: boolean;
}) {
  const moving = state === 'copying' || state === 'restoring';
  return (
    <div className="flex h-full items-center gap-4 pr-5 pl-7">
      {identity ? <IdentityMark identity={identity} kind={kind} size={60} state={state} badge /> : <StateIcon state={state} size={44} />}
      <span className={mono ? 'num min-w-0 flex-1 truncate text-[36px] font-semibold' : 'min-w-0 flex-1 truncate text-[40px] font-semibold tracking-[-0.02em]'}>
        {title}
      </span>
      {identity && moving && <StateIcon state={state} size={40} color="var(--id-vivid)" />}
    </div>
  );
}
