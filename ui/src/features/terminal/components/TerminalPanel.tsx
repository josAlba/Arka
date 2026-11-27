/**
 * The terminal panel (SDD §14.11): a bottom panel with one tab per session (the server's
 * name and identity), collapsible to its tab strip and expandable to the whole window. It
 * sits in the flow of the window, above the run dock (which floats over it: `--term-h`).
 */
import { ChevronDown, ChevronUp, LoaderCircle, Maximize2, Minimize2, Minus, Plus, RotateCw, Search, SquareTerminal, TriangleAlert, Unplug, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useLayoutEffect, useRef, type PointerEvent as ReactPointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSchematic } from '@/lib/ipc';
import { IdentityMark } from '@/shell/IdentityMark';
import { applyFontSize, closeOrphanSessions, closeTab, reconnect, refreshThemes, setShortcutHandler } from '../session';
import { FONT_DEFAULT, HEIGHT_MIN, useTerminalUi, type TerminalTab } from '../store';
import { panelShortcut } from '../model/shortcuts';
import { TerminalSearch } from './TerminalSearch';
import { TerminalView } from './TerminalView';
import '../terminal.css';

const HEADER_H = 36;

export function TerminalPanel() {
  const { t } = useTranslation('terminal');
  const { reduced } = useMotionPreference();
  const tabs = useTerminalUi((s) => s.tabs);
  const active = useTerminalUi((s) => s.active);
  const mode = useTerminalUi((s) => s.mode);
  const height = useTerminalUi((s) => s.height);
  const fontSize = useTerminalUi((s) => s.fontSize);
  const searchOpen = useTerminalUi((s) => s.searchOpen);
  const ui = useTerminalUi.getState;
  const ref = useRef<HTMLElement>(null);
  const visible = tabs.length > 0;
  const current = tabs.find((tab) => tab.key === active) ?? tabs[0];

  useEffect(() => closeOrphanSessions(), []);

  useEffect(() => {
    setShortcutHandler((event) => {
      const action = panelShortcut(event);
      if (!action) return false;
      // The clipboard keys go to the browser (copy / paste events), not to the shell.
      if (action === 'clipboard') return true;
      event.preventDefault();
      if (action === 'search') ui().setSearchOpen(true);
      else if (action === 'bigger') ui().zoom(1);
      else if (action === 'smaller') ui().zoom(-1);
      else ui().zoom(FONT_DEFAULT - ui().fontSize);
      return true;
    });
    return () => setShortcutHandler(() => false);
  }, [ui]);

  useEffect(() => applyFontSize(fontSize), [fontSize]);

  // Both themes: the terminals read their `--term-*` tokens again.
  useEffect(() => {
    const observer = new MutationObserver(() => refreshThemes());
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  }, []);

  // The run dock floats above the panel.
  useLayoutEffect(() => {
    const root = document.documentElement;
    const el = ref.current;
    if (!visible || !el || mode === 'full') {
      root.style.setProperty('--term-h', '0px');
      return;
    }
    const update = () => root.style.setProperty('--term-h', `${el.getBoundingClientRect().height}px`);
    update();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(update);
    ro?.observe(el);
    return () => {
      ro?.disconnect();
      root.style.setProperty('--term-h', '0px');
    };
  }, [visible, mode]);

  const startResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = height;
    const max = Math.max(HEIGHT_MIN, window.innerHeight - 220);
    const move = (ev: PointerEvent) => ui().setHeight(Math.min(max, startH + (startY - ev.clientY)));
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
    };
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  const full = mode === 'full';
  const collapsed = mode === 'collapsed';

  return (
    <AnimatePresence>
      {visible && current && (
        <motion.section
          ref={ref}
          key="terminal-panel"
          role="region"
          aria-label={t('panel.label')}
          initial={reduced ? { opacity: 0 } : { opacity: 0, y: 24 }}
          animate={{ opacity: 1, y: 0 }}
          exit={reduced ? { opacity: 0 } : { opacity: 0, y: 24 }}
          transition={reduced ? reducedPreset : spring.soft}
          data-mode={mode}
          className={cx(
            'terminal-panel flex shrink-0 flex-col border-t border-border-2 bg-bg-1',
            full ? 'fixed inset-x-0 top-[52px] bottom-0 z-30' : 'relative z-20',
          )}
          style={full ? { paddingBottom: 'var(--dock-h, 0px)' } : { height: collapsed ? HEADER_H : height }}
        >
          {!full && !collapsed && (
            <div
              role="separator"
              aria-orientation="horizontal"
              aria-label={t('panel.resize')}
              onPointerDown={startResize}
              className="absolute -top-1 right-0 left-0 z-10 h-2 cursor-row-resize"
            />
          )}
          <header className="flex shrink-0 items-center gap-2 border-b border-border-1 pr-2 pl-2" style={{ height: HEADER_H }}>
            <SquareTerminal size={15} className="ml-1 shrink-0 text-fg-3" aria-hidden />
            <div role="tablist" aria-label={t('panel.tabs')} className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
              {tabs.map((tab) => (
                <TabButton key={tab.key} tab={tab} selected={tab.key === current.key} />
              ))}
            </div>
            <span className="num hidden text-xs text-fg-3 lg:inline" aria-live="polite">
              {t('font.size', { size: fontSize })}
            </span>
            <IconButton size="sm" label={t('font.smaller')} icon={<Minus size={14} />} onClick={() => ui().zoom(-1)} />
            <IconButton size="sm" label={t('font.bigger')} icon={<Plus size={14} />} onClick={() => ui().zoom(1)} />
            <IconButton size="sm" label={t('search.label')} icon={<Search size={14} />} onClick={() => ui().setSearchOpen(!searchOpen)} disabled={collapsed} />
            <IconButton
              size="sm"
              label={collapsed ? t('panel.expand') : t('panel.collapse')}
              icon={collapsed ? <ChevronUp size={15} /> : <ChevronDown size={15} />}
              onClick={() => ui().setMode(collapsed ? 'open' : 'collapsed')}
            />
            <IconButton
              size="sm"
              label={full ? t('panel.exitFullscreen') : t('panel.fullscreen')}
              icon={full ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
              onClick={() => ui().setMode(full ? 'open' : 'full')}
            />
          </header>
          {!collapsed && (
            <div className="relative min-h-0 flex-1" role="tabpanel" aria-label={current.serverName}>
              <TerminalView key={current.key} tabKey={current.key} label={t('panel.label') + ' · ' + current.serverName} />
              {searchOpen && <TerminalSearch tabKey={current.key} />}
              <AnimatePresence>
                {current.status !== 'open' && <StatusBar key={`${current.key}-${current.status}`} tab={current} />}
              </AnimatePresence>
            </div>
          )}
          <p className="sr-only">{t('panel.privacy')}</p>
        </motion.section>
      )}
    </AnimatePresence>
  );
}

function TabButton({ tab, selected }: { tab: TerminalTab; selected: boolean }) {
  const { t } = useTranslation('terminal');
  const { data } = useSchematic();
  const server = data?.servers.find((s) => s.id === tab.serverId);
  const name = tab.serverName || server?.name || '…';
  const folder = tab.cwd ? tab.cwd.split(/[\\/]/).filter(Boolean).pop() : null;
  const statusLabel = statusText(t, tab, name);
  return (
    <div
      className={cx(
        'group flex h-7 shrink-0 items-center gap-1.5 rounded-sm border pr-1 pl-1.5 text-xs transition-colors duration-150',
        selected ? 'border-border-2 bg-bg-2 text-fg-1' : 'border-transparent text-fg-2 hover:bg-hover hover:text-fg-1',
      )}
    >
      <button
        type="button"
        role="tab"
        aria-selected={selected}
        aria-label={`${name}${folder ? ` · ${folder}` : ''} · ${statusLabel}`}
        onClick={() => useTerminalUi.getState().setActive(tab.key)}
        className="flex min-w-0 items-center gap-1.5"
      >
        <IdentityMark identity={server?.identity} accesses={server?.accesses} size={16} />
        <span className="max-w-36 truncate font-medium">{name}</span>
        {folder && <span className="num max-w-28 truncate text-fg-3">{folder}</span>}
        <TabStatusIcon tab={tab} />
      </button>
      <Tooltip content={t('panel.closeTab', { name })}>
        <button
          type="button"
          aria-label={t('panel.closeTab', { name })}
          onClick={() => closeTab(tab.key)}
          className="flex size-5 items-center justify-center rounded-[4px] text-fg-3 opacity-70 hover:bg-hover hover:text-fg-1 group-hover:opacity-100"
        >
          <X size={12} aria-hidden />
        </button>
      </Tooltip>
    </div>
  );
}

function TabStatusIcon({ tab }: { tab: TerminalTab }) {
  const { reduced } = useMotionPreference();
  switch (tab.status) {
    case 'connecting':
      return <LoaderCircle size={12} className={cx('text-fg-3', !reduced && 'animate-spin')} aria-hidden />;
    case 'lost':
      return <Unplug size={12} className="text-warn" aria-hidden />;
    case 'failed':
      return <TriangleAlert size={12} className="text-err" aria-hidden />;
    case 'exited':
      return <span aria-hidden className="size-1.5 rounded-full bg-[var(--line-off)]" />;
    default:
      return <span aria-hidden className="size-1.5 rounded-full bg-ok" />;
  }
}

type T = ReturnType<typeof useTranslation<'terminal'>>['t'];

function statusText(t: T, tab: TerminalTab, name: string): string {
  switch (tab.status) {
    case 'connecting':
      return t('status.connecting', { name });
    case 'lost':
      return t('status.lost', { name });
    case 'failed':
      return t('status.failed');
    case 'exited':
      return tab.exitCode != null && tab.exitCode !== 0 ? t('status.exitedCode', { code: tab.exitCode }) : t('status.exited');
    default:
      return t('status.open');
  }
}

function errorMessage(t: T, tab: TerminalTab, name: string): string {
  switch (tab.error) {
    case 'hostKeyUnknown':
      return t('errors.hostKeyUnknown', { name });
    case 'hostKeyMismatch':
      return t('errors.hostKeyMismatch', { name });
    case 'auth':
      return t('errors.auth');
    case 'network':
      return t('errors.network', { name });
    case 'tooMany':
      return t('errors.tooMany');
    default:
      return t('errors.generic', { message: tab.detail ?? '' });
  }
}

/** What happens with a session that is not running: connecting, ended, lost or failed. */
function StatusBar({ tab }: { tab: TerminalTab }) {
  const { t } = useTranslation('terminal');
  const { reduced } = useMotionPreference();
  const { data } = useSchematic();
  const name = tab.serverName || data?.servers.find((s) => s.id === tab.serverId)?.name || '…';
  const tone = tab.status === 'failed' ? 'err' : tab.status === 'lost' ? 'warn' : 'neutral';
  return (
    <motion.div
      role="status"
      initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0 }}
      transition={reduced ? reducedPreset : quick}
      className={cx(
        'absolute right-3 bottom-3 left-3 z-10 flex items-center gap-3 rounded-sm border bg-bg-1/95 px-3 py-2 text-sm shadow-float',
        tone === 'err' ? 'border-[color-mix(in_oklab,var(--line-err)_45%,transparent)]' : tone === 'warn' ? 'border-[color-mix(in_oklab,var(--line-warn)_45%,transparent)]' : 'border-border-2',
      )}
    >
      {tab.status === 'connecting' && <LoaderCircle size={15} className={cx('text-fg-3', !reduced && 'animate-spin')} aria-hidden />}
      {tab.status === 'lost' && <Unplug size={15} className="text-warn" aria-hidden />}
      {tab.status === 'failed' && <TriangleAlert size={15} className="text-err" aria-hidden />}
      {tab.status === 'exited' && <SquareTerminal size={15} className="text-fg-3" aria-hidden />}
      <span className="min-w-0 flex-1 truncate text-fg-1">
        {tab.status === 'failed' ? errorMessage(t, tab, name) : statusText(t, tab, name)}
      </span>
      {(tab.status === 'lost' || tab.status === 'exited' || tab.status === 'failed') && (
        <Button size="sm" variant={tab.status === 'exited' ? 'secondary' : 'primary'} icon={<RotateCw size={13} aria-hidden />} onClick={() => reconnect(tab.key)}>
          {tab.status === 'failed' ? t('actions.retry') : t('actions.reconnect')}
        </Button>
      )}
      {tab.status !== 'connecting' && (
        <Button size="sm" variant="ghost" onClick={() => closeTab(tab.key)}>
          {t('actions.close')}
        </Button>
      )}
    </motion.div>
  );
}
