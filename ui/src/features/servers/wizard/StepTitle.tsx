import { useEffect, useRef, type ReactNode } from 'react';

/**
 * Title and one line of context at the top of each step. The title takes the focus when the
 * step appears, so keyboard and screen-reader users start reading the new step (not `body`);
 * a step whose first field is what everyone does next (the alias) focuses that field instead.
 */
export function StepTitle({ title, body, aside, focus = true }: { title: string; body?: ReactNode; aside?: ReactNode; focus?: boolean }) {
  const ref = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (focus) ref.current?.focus({ preventScroll: true });
    // Only when the step appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return (
    <div className="mb-6 flex items-end justify-between gap-4">
      <div className="min-w-0">
        <h2 ref={ref} tabIndex={-1} className="text-xl font-semibold tracking-[-0.02em] text-fg-1 outline-none" data-step-title>
          {title}
        </h2>
        {body && <p className="mt-1 max-w-[620px] text-sm leading-relaxed text-fg-2">{body}</p>}
      </div>
      {aside}
    </div>
  );
}
