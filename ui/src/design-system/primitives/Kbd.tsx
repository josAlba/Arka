import type { ReactNode } from 'react';

export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="num inline-flex h-5 min-w-5 items-center justify-center rounded-[5px] border border-border-2 px-1 text-[11px] text-fg-3">
      {children}
    </kbd>
  );
}
