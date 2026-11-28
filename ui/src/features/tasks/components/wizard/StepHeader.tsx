import type { ReactNode } from 'react';

/** Title + one line of context at the top of each wizard step. */
export function StepHeader({ title, body, aside }: { title: string; body?: ReactNode; aside?: ReactNode }) {
  return (
    <div className="mb-5 flex items-end justify-between gap-4">
      <div className="min-w-0">
        <h2 className="text-xl font-semibold tracking-[-0.02em] text-fg-1">{title}</h2>
        {body && <p className="mt-1 text-sm text-fg-2">{body}</p>}
      </div>
      {aside}
    </div>
  );
}
