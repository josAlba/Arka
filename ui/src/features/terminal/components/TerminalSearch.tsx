/** ⌘F in the terminal: find in the scrollback (Enter next, ⇧Enter previous, Esc closes). */
import { ChevronDown, ChevronUp, X } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton } from '@/design-system/primitives';
import { xtermOf } from '../session';
import { useTerminalUi } from '../store';

export function TerminalSearch({ tabKey }: { tabKey: string }) {
  const { t } = useTranslation('terminal');
  const setOpen = useTerminalUi((s) => s.setSearchOpen);
  const input = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState('');
  const [missing, setMissing] = useState(false);

  useEffect(() => {
    input.current?.focus();
    input.current?.select();
    return () => xtermOf(tabKey)?.clearSearch();
  }, [tabKey]);

  const find = (forward: boolean, q = query) => {
    const xterm = xtermOf(tabKey);
    if (!xterm || !q) {
      setMissing(false);
      xterm?.clearSearch();
      return;
    }
    setMissing(!(forward ? xterm.findNext(q) : xterm.findPrevious(q)));
  };
  const close = () => {
    setOpen(false);
    xtermOf(tabKey)?.focus();
  };

  return (
    <div role="search" aria-label={t('search.label')} className="absolute top-2 right-3 z-10 flex items-center gap-1 rounded-sm border border-border-2 bg-bg-1 p-1 shadow-float">
      <input
        ref={input}
        value={query}
        aria-label={t('search.label')}
        aria-invalid={missing || undefined}
        placeholder={t('search.placeholder')}
        onChange={(e) => {
          setQuery(e.target.value);
          find(true, e.target.value);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            find(!e.shiftKey);
          } else if (e.key === 'Escape') {
            e.preventDefault();
            close();
          }
        }}
        className="num h-7 w-48 rounded-[5px] bg-bg-2 px-2 text-xs text-fg-1 outline-none placeholder:text-fg-3 aria-invalid:text-err"
      />
      {missing && (
        <span role="status" className="px-1 text-xs text-fg-3">
          {t('search.none')}
        </span>
      )}
      <IconButton size="sm" label={t('search.previous')} icon={<ChevronUp size={14} />} onClick={() => find(false)} />
      <IconButton size="sm" label={t('search.next')} icon={<ChevronDown size={14} />} onClick={() => find(true)} />
      <IconButton size="sm" label={t('search.close')} icon={<X size={14} />} onClick={close} />
    </div>
  );
}
