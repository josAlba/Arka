/** A titled block of the container side panel. */
import type { ReactNode } from 'react';

export function Section({ title, icon, aside, children, testId }: { title: string; icon?: ReactNode; aside?: ReactNode; children: ReactNode; testId?: string }) {
  return (
    <section className="flex flex-col gap-2 border-t border-border-1 px-5 py-4" data-testid={testId}>
      <div className="flex items-center justify-between gap-2">
        <h3 className="flex items-center gap-1.5 text-xs font-semibold tracking-wide text-fg-2 uppercase">
          {icon}
          {title}
        </h3>
        {aside}
      </div>
      {children}
    </section>
  );
}
