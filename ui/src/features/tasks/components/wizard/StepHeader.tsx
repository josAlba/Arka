import type { ReactNode } from 'react';
import { useStepTitleFocus } from '@/design-system/useStepTitleFocus';

/** Title + one line of context at the top of each wizard step. */
export function StepHeader({ title, body, aside }: { title: string; body?: ReactNode; aside?: ReactNode }) {
  const ref = useStepTitleFocus();
  return (
    <div className="mb-5 flex items-end justify-between gap-4">
      <div className="min-w-0">
        <h2 ref={ref} tabIndex={-1} data-step-title className="text-xl font-semibold tracking-[-0.02em] text-fg-1 outline-none">
          {title}
        </h2>
        {body && <p className="mt-1 text-sm text-fg-2">{body}</p>}
      </div>
      {aside}
    </div>
  );
}
