/** Gear menu: theme, motion and language, plus a link to the Settings screen. */
import * as Menu from '@radix-ui/react-dropdown-menu';
import { Check, Settings } from 'lucide-react';
import { motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import type { MotionSetting, ThemeSetting } from '@/design-system/preferences';
import { LANGUAGES, type Language } from '@/i18n';
import { navigate, useRoute } from '@/app/router';
import { NavIndicator } from './NavIndicator';

const THEMES: ThemeSetting[] = ['dark', 'light', 'system'];
const MOTIONS: MotionSetting[] = ['full', 'reduced', 'system'];

export function SettingsMenu() {
  const { t, i18n } = useTranslation();
  const theme = useTheme();
  const motionPref = useMotionPreference();
  const { reduced } = motionPref;
  const route = useRoute((s) => s.route);

  return (
    <Menu.Root>
      <span className="relative">
        {/* On Ajustes, the gear wears the mark of the current section (SDD §14.2). */}
        {route === 'settings' && <NavIndicator icon />}
        <Menu.Trigger asChild>
          <IconButton
            label={t('settingsMenu.open')}
            icon={<Settings size={17} />}
            tooltip={false}
            aria-current={route === 'settings' ? 'page' : undefined}
            className={route === 'settings' ? 'relative text-fg-1' : 'relative'}
          />
        </Menu.Trigger>
      </span>
      <Menu.Portal>
        <Menu.Content align="end" sideOffset={8} asChild>
          <motion.div
            initial={{ opacity: 0, y: reduced ? 0 : -4, scale: reduced ? 1 : 0.98 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            transition={reduced ? reducedPreset : quick}
            className="z-50 w-60 rounded-md border border-border-2 bg-bg-1 p-1.5 text-sm shadow-float"
          >
            <Group label={t('settingsMenu.theme')}>
              <Menu.RadioGroup value={theme.setting} onValueChange={(v) => theme.setSetting(v as ThemeSetting) /* values come from THEMES */}>
                {THEMES.map((v) => (
                  <Radio key={v} value={v} label={t(`settingsMenu.themes.${v}`)} />
                ))}
              </Menu.RadioGroup>
            </Group>
            <Group label={t('settingsMenu.motion')}>
              <Menu.RadioGroup value={motionPref.setting} onValueChange={(v) => motionPref.setSetting(v as MotionSetting) /* values come from MOTIONS */}>
                {MOTIONS.map((v) => (
                  <Radio key={v} value={v} label={t(`settingsMenu.motions.${v}`)} />
                ))}
              </Menu.RadioGroup>
            </Group>
            <Group label={t('settingsMenu.language')}>
              <Menu.RadioGroup value={i18n.language} onValueChange={(v) => void i18n.changeLanguage(v)}>
                {LANGUAGES.map((v: Language) => (
                  <Radio key={v} value={v} label={t(`settingsMenu.languages.${v}`)} />
                ))}
              </Menu.RadioGroup>
            </Group>
            <Menu.Separator className="my-1 h-px bg-border-1" />
            <Menu.Item
              onSelect={() => navigate('settings')}
              className="flex h-8 items-center rounded-sm px-2 text-fg-2 outline-none data-[highlighted]:bg-hover data-[highlighted]:text-fg-1"
            >
              {t('settingsMenu.all')}
            </Menu.Item>
          </motion.div>
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}

function Group({ label, children }: { label: string; children: ReactNode }) {
  return (
    <Menu.Group className="mb-1">
      <Menu.Label className="px-2 pt-1.5 pb-1 text-xs text-fg-3">{label}</Menu.Label>
      {children}
    </Menu.Group>
  );
}

function Radio({ value, label }: { value: string; label: string }) {
  return (
    <Menu.RadioItem
      value={value}
      onSelect={(e) => e.preventDefault()}
      className="flex h-8 items-center gap-2 rounded-sm px-2 text-fg-1 outline-none data-[highlighted]:bg-hover"
    >
      <span className="grid size-4 place-items-center">
        <Menu.ItemIndicator>
          <Check size={14} className="text-ok" aria-hidden />
        </Menu.ItemIndicator>
      </span>
      {label}
    </Menu.RadioItem>
  );
}
