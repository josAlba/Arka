/** Settings building blocks: a titled section with a card of rows (label + hint ↔ control). */
import type { ReactNode } from 'react';
import { cx } from '@/design-system/cx';

export function Section({ id, title, children }: { id: string; title: string; children: ReactNode }) {
  return (
    <section id={`settings-${id}`} data-section={id} aria-labelledby={`settings-${id}-title`} className="scroll-mt-6 pb-10">
      <h2 id={`settings-${id}-title`} className="mb-3 text-lg font-semibold tracking-[-0.01em] text-fg-1">
        {title}
      </h2>
      <div className="divide-y divide-border-1 rounded-md border border-border-1 bg-bg-2 shadow-node">{children}</div>
    </section>
  );
}

export function Row({
  label,
  hint,
  control,
  children,
  htmlFor,
  stacked,
}: {
  label: ReactNode;
  hint?: ReactNode;
  control?: ReactNode;
  children?: ReactNode;
  htmlFor?: string;
  /** Control below the label (wide controls). */
  stacked?: boolean;
}) {
  return (
    <div className="px-5 py-4">
      <div className={cx('flex gap-6', stacked ? 'flex-col gap-3' : 'items-center justify-between')}>
        <div className="min-w-0">
          {htmlFor ? (
            <label htmlFor={htmlFor} className="text-sm font-medium text-fg-1">
              {label}
            </label>
          ) : (
            <p className="text-sm font-medium text-fg-1">{label}</p>
          )}
          {hint && <p className="mt-0.5 max-w-[52ch] text-xs leading-relaxed text-fg-3">{hint}</p>}
        </div>
        {control && <div className={cx(stacked ? 'w-full' : 'shrink-0')}>{control}</div>}
      </div>
      {children}
    </div>
  );
}
