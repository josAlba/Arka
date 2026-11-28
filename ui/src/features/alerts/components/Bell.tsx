/**
 * The bell of the top bar (SDD §14.14): unread count (red with a critical one, amber
 * otherwise; `countUp`), a single shake when a critical alert arrives (`alarm`, not with
 * reduced motion) and a dropdown with the last 20 grouped Hoy / Ayer / Anteriores. ⌘⇧N
 * opens it. Opening it marks what it lists as read after a moment (the badge empties; the
 * rows keep their "new" dot until the list refetches). New alerts are announced politely.
 */
import { Bell as BellIcon, CheckCheck } from 'lucide-react';
import { AnimatePresence, motion, useAnimationControls } from 'motion/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { alarm, quick, reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Button, CountUp, Kbd } from '@/design-system/primitives';
import { TONE_COLOR } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useLocale, useNow } from '@/lib/hooks';
import { useAlertSummary, useMarkAlertsRead, useRecentAlerts } from '@/lib/ipc-alerts';
import { openAlerts } from '../entry';
import { alertTexts, badgeCount, bellTone, groupByDay } from '../model/text';
import { useAlertsUi } from '../store';
import { AlertItem } from './AlertItem';
import { useRoute } from '@/app/router';
import { NavIndicator } from '@/shell/NavIndicator';

/** How long the dropdown stays open before what it lists counts as read. */
const READ_AFTER_MS = 1_500;

export function Bell() {
  const { t } = useTranslation('alerts');
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const route = useRoute((s) => s.route);
  const open = useAlertsUi((s) => s.panelOpen);
  const setOpen = useAlertsUi((s) => s.setPanelOpen);
  const summary = useAlertSummary().data;
  const recent = useRecentAlerts();
  const markRead = useMarkAlertsRead();
  const controls = useAnimationControls();
  const rootRef = useRef<HTMLDivElement>(null);
  const [announce, setAnnounce] = useState('');
  const [shake, setShake] = useState(0);
  const [seen, setSeen] = useState<{ unread: number; critical: number } | null>(null);
  const tone = bellTone(summary);
  const items = useMemo(() => recent.data?.items ?? [], [recent.data]);

  // A new alert: announced politely, and the bell shakes once if it is critical.
  if (summary && (seen?.unread !== summary.unread || seen.critical !== summary.unreadCritical)) {
    setSeen({ unread: summary.unread, critical: summary.unreadCritical });
    if (seen && summary.unread > seen.unread && items[0]) setAnnounce(alertTexts(t, items[0], locale).title);
    if (seen && summary.unreadCritical > seen.critical) setShake((n) => n + 1);
  }
  useEffect(() => {
    if (shake > 0 && !reduced) void controls.start({ x: [...alarm.x], transition: { duration: alarm.duration, ease: alarm.ease } });
  }, [shake, reduced, controls]);

  // ⌘⇧N (Ctrl+Shift+N) toggles the dropdown.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        setOpen(!useAlertsUi.getState().panelOpen);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [setOpen]);

  // Click outside or Escape closes it.
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (rootRef.current && e.target instanceof Node && !rootRef.current.contains(e.target)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    window.addEventListener('pointerdown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [open, setOpen]);

  // Open for a moment: what it lists is read.
  const unreadIds = items.filter((a) => !a.read).map((a) => a.id).join(',');
  useEffect(() => {
    if (!open || !unreadIds) return;
    const id = setTimeout(() => markRead.mutate(unreadIds.split(',')), READ_AFTER_MS);
    return () => clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `markRead` is stable enough; the ids drive it
  }, [open, unreadIds]);

  const label = summary && summary.unread > 0 ? `${t('bell.label')}: ${t('bell.unread', { count: summary.unread })}` : `${t('bell.label')}: ${t('bell.none')}`;
  const groups = groupByDay(items, now);

  return (
    <div ref={rootRef} className="relative">
      {/* On the notifications centre, the bell wears the mark of the current section (SDD §14.2). */}
      {route === 'notifications' && <NavIndicator icon />}
      <span className="sr-only" aria-live="polite" data-testid="alerts-live">
        {announce}
      </span>
      <motion.button
        type="button"
        animate={controls}
        aria-label={label}
        aria-expanded={open}
        aria-haspopup="dialog"
        data-testid="alerts-bell"
        title={`${t('bell.label')} (${t('bell.shortcut')})`}
        onClick={() => setOpen(!open)}
        className={cx('relative grid size-8 place-items-center rounded-sm text-fg-2 transition-colors hover:bg-hover hover:text-fg-1', open && 'bg-hover text-fg-1')}
      >
        <BellIcon size={16} aria-hidden />
        <AnimatePresence>
          {tone && summary && (
            <motion.span
              key="badge"
              data-testid="alerts-badge"
              data-tone={tone}
              initial={{ opacity: 0, scale: reduced ? 1 : 0.6 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : spring.snappy}
              className="num absolute -top-1 -right-1 grid h-4 min-w-4 place-items-center rounded-full px-1 text-[10px] leading-none font-semibold text-accent-fg"
              style={{ background: TONE_COLOR[tone] }}
              aria-hidden
            >
              {summary.unread > 99 ? badgeCount(summary.unread) : <CountUp value={summary.unread} format={(n) => String(Math.round(n))} />}
            </motion.span>
          )}
        </AnimatePresence>
      </motion.button>
      <AnimatePresence>
        {open && (
          <motion.div
            key="panel"
            role="dialog"
            aria-label={t('panel.title')}
            data-testid="alerts-panel"
            initial={{ opacity: 0, y: reduced ? 0 : -6, scale: reduced ? 1 : 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="absolute top-10 right-0 z-50 flex max-h-[min(640px,80vh)] w-[420px] flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float"
          >
            <div className="flex items-center justify-between gap-2 border-b border-border-1 px-4 py-3">
              <h2 className="text-sm font-semibold text-fg-1">{t('panel.title')}</h2>
              <div className="flex items-center gap-1">
                <Kbd>{t('bell.shortcut')}</Kbd>
                <Button
                  size="sm"
                  variant="ghost"
                  icon={<CheckCheck size={13} aria-hidden />}
                  disabled={!summary || summary.unread === 0}
                  onClick={() => markRead.mutate(undefined)}
                >
                  {t('panel.markAll')}
                </Button>
              </div>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-1.5" aria-live="polite">
              {items.length === 0 ? (
                <div className="px-4 py-10 text-center">
                  <p className="text-sm font-medium text-fg-1">{recent.isLoading ? t('panel.loading') : t('panel.empty')}</p>
                  {!recent.isLoading && <p className="mt-1 text-xs text-fg-3">{t('panel.emptyHint')}</p>}
                </div>
              ) : (
                groups.map((g) => (
                  <section key={g.group} aria-label={t(`groups.${g.group}`)}>
                    <h3 className="px-3 pt-2 pb-1 text-[11px] font-semibold tracking-wide text-fg-3 uppercase">{t(`groups.${g.group}`)}</h3>
                    <ul>
                      <AnimatePresence initial={false}>
                        {g.alerts.map((a, i) => (
                          <motion.li
                            key={a.id}
                            layout={!reduced}
                            initial={{ opacity: 0, y: reduced ? 0 : -8 }}
                            animate={{ opacity: 1, y: 0 }}
                            exit={{ opacity: 0 }}
                            transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i, stagger.listMax) * stagger.list }}
                          >
                            <AlertItem alert={a} compact />
                          </motion.li>
                        ))}
                      </AnimatePresence>
                    </ul>
                  </section>
                ))
              )}
            </div>
            <div className="border-t border-border-1 p-2">
              <Button className="w-full justify-center" variant="secondary" onClick={() => openAlerts()} data-testid="alerts-view-all">
                {t('panel.viewAll')}
              </Button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
