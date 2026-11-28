/**
 * Layout of the secondary screens (Tareas, Registro, Servidores, Ajustes):
 * a header with title, a short live summary and actions, then a scrolling body
 * that leaves room for the run dock (`--dock-h`). The KPI strip is reserved for
 * the schematic; each screen states its own figures in the header.
 */
import type { ReactNode } from 'react';
import { cx } from '@/design-system/cx';

export interface ScreenProps {
  title: string;
  summary?: ReactNode;
  actions?: ReactNode;
  /** Content between the header and the body (tabs, filters). */
  toolbar?: ReactNode;
  children: ReactNode;
  /** The body manages its own scroll (virtualized lists). */
  fixedBody?: boolean;
  className?: string;
}

export function Screen({ title, summary, actions, toolbar, children, fixedBody, className }: ScreenProps) {
  return (
    <div className="flex h-full flex-col">
      <header className="mx-auto flex w-full max-w-[1320px] shrink-0 items-end gap-6 px-8 pt-7 pb-4">
        <div className="min-w-0 flex-1">
          <h1 className="text-[28px] leading-none font-semibold tracking-[-0.03em] text-fg-1">{title}</h1>
          {summary && <div className="mt-2.5 flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-fg-2">{summary}</div>}
        </div>
        {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
      </header>
      {toolbar && <div className="mx-auto w-full max-w-[1320px] shrink-0 px-8">{toolbar}</div>}
      <div
        className={cx(
          'min-h-0 flex-1',
          fixedBody ? 'flex flex-col' : 'overflow-y-auto overscroll-contain',
          className,
        )}
        // Scrolling an element into view (focus, find, a drag) keeps it clear of the run dock.
        style={fixedBody ? { paddingBottom: 'var(--dock-h, 0px)' } : { scrollPaddingBottom: 'calc(var(--dock-h, 0px) + 16px)' }}
      >
        {fixedBody ? (
          <div className="mx-auto flex min-h-0 w-full max-w-[1320px] flex-1 flex-col px-8">{children}</div>
        ) : (
          <div className="mx-auto w-full max-w-[1320px] px-8 pt-2 pb-8" style={{ paddingBottom: 'calc(var(--dock-h, 0px) + 32px)' }}>
            {children}
          </div>
        )}
      </div>
    </div>
  );
}
