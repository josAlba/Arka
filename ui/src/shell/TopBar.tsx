/** Translucent top bar: brand, 4 sections with a sliding indicator, ⌘K and settings. */
import { Search } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Kbd } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { NAV_ROUTES, navigate, useRoute } from '@/app/router';
import { useContainersVisible } from '@/features/containers/hooks/useContainersVisible';
import { TOP_BAR_HEIGHT, titleBarInset } from '@/lib/platform';
import { ArkaMark } from './ArkaMark';
import { useCommandPalette } from './commandPaletteStore';
import { SettingsMenu } from './SettingsMenu';
import { Bell } from '@/features/alerts/components/Bell';

export function TopBar() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const route = useRoute((s) => s.route);
  const openPalette = useCommandPalette((s) => s.setOpen);
  // The Containers tab only shows when some server has a Docker access (SDD §14.2).
  const containers = useContainersVisible();

  return (
    <header
      data-tauri-drag-region
      className="glass relative z-40 flex shrink-0 items-center gap-6 border-b border-border-1 pr-3"
      // macOS: a unified toolbar, the traffic lights centred on it and the logo after them
      // (`trafficLightPosition`, SDD §14.2); Windows has a native title bar.
      style={{ height: TOP_BAR_HEIGHT, paddingLeft: titleBarInset() }}
    >
      <div className="flex items-center gap-2" data-tauri-drag-region>
        <ArkaMark />
        <span className="text-[15px] font-semibold tracking-[-0.02em]">{t('app.name')}</span>
      </div>
      <nav aria-label={t('nav.label')}>
        <ul className="flex items-center gap-0.5">
          {NAV_ROUTES.filter((r) => r !== 'containers' || containers || route === 'containers').map((r) => {
            const active = r === route;
            return (
              <li key={r} className="relative">
                {active && (
                  <motion.span
                    layoutId="nav-indicator"
                    className="absolute inset-0 rounded-sm bg-hover"
                    transition={reduced ? reducedPreset : spring.snappy}
                  />
                )}
                {active && (
                  <motion.span
                    layoutId="nav-underline"
                    className="absolute right-3 -bottom-[9px] left-3 h-[2px] rounded-full bg-accent"
                    transition={reduced ? reducedPreset : spring.snappy}
                  />
                )}
                <button
                  type="button"
                  aria-current={active ? 'page' : undefined}
                  onClick={() => navigate(r)}
                  className={cx(
                    'relative h-8 rounded-sm px-3 text-sm font-medium transition-colors duration-150',
                    active ? 'text-fg-1' : 'text-fg-2 hover:text-fg-1',
                  )}
                >
                  {t(`nav.${r}`)}
                </button>
              </li>
            );
          })}
        </ul>
      </nav>
      <div className="ml-auto flex items-center gap-2">
        <button
          type="button"
          onClick={() => openPalette(true)}
          className="flex h-8 w-64 items-center gap-2 rounded-sm border border-border-1 bg-bg-0/40 px-2.5 text-sm text-fg-3 transition-colors hover:border-border-2 hover:text-fg-2"
        >
          <Search size={14} aria-hidden />
          <span className="flex-1 text-left">{t('nav.search')}</span>
          <Kbd>⌘K</Kbd>
        </button>
        <Bell />
        <SettingsMenu />
      </div>
    </header>
  );
}
