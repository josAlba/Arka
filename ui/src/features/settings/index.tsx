/**
 * Ajustes (SDD §14.4): repository (with its free space), staging, concurrency,
 * login item, notifications and webhook, verification, container monitoring (pause and
 * mode of each server), configuration (export /
 * import), appearance, updates and diagnostics (with "Reconstruir el registro"). A section nav on the
 * left follows the scroll (scroll-spy) and jumps to each section.
 */
import { Check } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Skeleton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useSettings } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { Screen } from '@/shell/Screen';
import { AppearanceSection } from './components/AppearanceSection';
import { ConfigSection } from './components/ConfigSection';
import { ContainersSection } from './components/ContainersSection';
import { DiagnosticsSection } from './components/DiagnosticsSection';
import { ExecutionSection } from './components/ExecutionSection';
import { RepositorySection } from './components/RepositorySection';
import { SystemSection } from './components/SystemSection';
import { BackgroundSection } from './components/BackgroundSection';
import { NetworkSection } from './components/NetworkSection';
import { VerificationSectionIfSupported } from './components/VerificationSection';
import { SpaceSettingsSection } from '@/features/alerts/space/SpaceSettingsSection';
import { useSaveSettings } from './hooks/useSaveSettings';
import { ConditionsSection, EmailSection, ReportSection } from '@/features/daily/components/DailySettings';
import { UpdatesSection } from '@/features/updates/components/UpdatesSection';
import { useUpdatesUi } from '@/features/updates/store';
import { DrillSettingsSection } from '@/features/drill/components/DrillSettingsSection';

const SECTIONS = ['repository', 'execution', 'conditions', 'background', 'system', 'verification', 'drill', 'space', 'report', 'email', 'network', 'containers', 'config', 'appearance', 'updates', 'diagnostics'] as const;
type SectionId = (typeof SECTIONS)[number];

export default function SettingsScreen() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const settings = useSettings();
  const saver = useSaveSettings();
  const scroller = useRef<HTMLDivElement>(null);
  const [active, setActive] = useState<SectionId>('repository');

  // Scroll-spy: the last section whose title has passed the top of the scroller is active.
  useEffect(() => {
    const root = scroller.current;
    if (!root || !settings.data) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const top = root.getBoundingClientRect().top + 96;
      let current: SectionId = SECTIONS[0];
      for (const id of SECTIONS) {
        const el = document.getElementById(`settings-${id}`);
        if (el && el.getBoundingClientRect().top <= top) current = id;
      }
      if (root.scrollTop + root.clientHeight >= root.scrollHeight - 4) current = SECTIONS[SECTIONS.length - 1] ?? current;
      setActive(current);
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    root.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      root.removeEventListener('scroll', onScroll);
      if (frame) cancelAnimationFrame(frame);
    };
  }, [settings.data]);

  // "Arka 0.7.0 disponible": straight to its section.
  const toUpdates = useUpdatesUi((s) => s.pending);
  const loaded = settings.data !== undefined;
  useEffect(() => {
    if (!toUpdates || !loaded) return;
    document.getElementById('settings-updates')?.scrollIntoView({ block: 'start' });
    useUpdatesUi.getState().done();
  }, [toUpdates, loaded]);

  const go = (id: SectionId) => {
    setActive(id);
    document.getElementById(`settings-${id}`)?.scrollIntoView({ behavior: reduced ? 'auto' : 'smooth', block: 'start' });
  };

  return (
    <Screen
      back="schematic"
      title={t('settings.title')}
      summary={<span>{t('settings.summary')}</span>}
      actions={
        <AnimatePresence>
          {saver.saved && (
            <motion.span
              key={saver.savedSeq}
              role="status"
              initial={{ opacity: 0, y: reduced ? 0 : 4 }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0 }}
              transition={reduced ? reducedPreset : quick}
              className="inline-flex h-7 items-center gap-1.5 rounded-full bg-tint-ok px-3 text-xs font-medium text-ok"
            >
              <Check size={13} aria-hidden />
              {t('settings.saved')}
            </motion.span>
          )}
        </AnimatePresence>
      }
      fixedBody
    >
      <div className="flex min-h-0 flex-1 gap-10">
        <nav aria-label={t('settings.nav')} className="w-48 shrink-0 pt-1">
          <ul className="flex flex-col gap-0.5">
            {SECTIONS.map((id) => (
              <li key={id} className="relative">
                {active === id && (
                  <motion.span
                    layoutId="settings-nav"
                    className="absolute inset-0 rounded-sm bg-hover"
                    transition={reduced ? reducedPreset : spring.snappy}
                  />
                )}
                <button
                  type="button"
                  aria-current={active === id ? 'true' : undefined}
                  onClick={() => go(id)}
                  className={cx(
                    'relative flex h-8 w-full items-center rounded-sm px-3 text-left text-sm transition-colors',
                    active === id ? 'font-medium text-fg-1' : 'text-fg-2 hover:text-fg-1',
                  )}
                >
                  {active === id && <span aria-hidden className="absolute top-2 bottom-2 left-0 w-[2px] rounded-full bg-accent" />}
                  {t(`settings.sections.${id}`)}
                </button>
              </li>
            ))}
          </ul>
        </nav>
        <div ref={scroller} className="min-h-0 flex-1 overflow-y-auto overscroll-contain pr-2">
          <div className="max-w-[760px] pt-1 pb-[30vh]">
            {settings.data ? (
              <>
                <RepositorySection settings={settings.data} saver={saver} />
                <ExecutionSection settings={settings.data} saver={saver} />
                <ConditionsSection />
                <BackgroundSection settings={settings.data} saver={saver} />
                <SystemSection settings={settings.data} saver={saver} />
                <VerificationSectionIfSupported settings={settings.data} saver={saver} />
                <DrillSettingsSection />
                <SpaceSettingsSection settings={settings.data} saver={saver} />
                <ReportSection />
                <EmailSection />
                <NetworkSection />
                <ContainersSection />
                <ConfigSection />
                <AppearanceSection />
                <UpdatesSection />
                <DiagnosticsSection />
              </>
            ) : settings.isError ? (
              <LoadError error={settings.error} onRetry={() => void settings.refetch()} />
            ) : (
              <div className="flex flex-col gap-4">
                <Skeleton className="h-48 rounded-md" />
                <Skeleton className="h-64 rounded-md" />
              </div>
            )}
          </div>
        </div>
      </div>
    </Screen>
  );
}
