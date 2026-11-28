/** Theme (with small previews), language and motion — UI preferences stored on this Mac. */
import { Check } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import type { MotionSetting, ThemeSetting } from '@/design-system/preferences';
import { Segmented } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme, type ResolvedTheme } from '@/design-system/useTheme';
import { LANGUAGES, type Language } from '@/i18n';
import { Row, Section } from './Section';

const THEMES: ThemeSetting[] = ['dark', 'light', 'system'];
const MOTIONS: MotionSetting[] = ['full', 'reduced', 'system'];

export function AppearanceSection() {
  const { t, i18n } = useTranslation();
  const theme = useTheme();
  const motionPref = useMotionPreference();
  const language: Language = LANGUAGES.find((l) => l === i18n.language) ?? 'es';
  return (
    <Section id="appearance" title={t('settings.sections.appearance')}>
      <Row label={t('settings.appearance.theme')} stacked>
        <div role="radiogroup" aria-label={t('settings.appearance.theme')} className="mt-1 grid grid-cols-3 gap-3">
          {THEMES.map((v) => {
            const active = theme.setting === v;
            return (
              <button
                key={v}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => theme.setSetting(v)}
                className={cx(
                  'group flex flex-col gap-2 rounded-md border p-2 text-left transition-colors duration-150',
                  active ? 'border-accent bg-tint-ok' : 'border-border-2 hover:border-fg-3',
                )}
              >
                <ThemePreview variant={v} current={theme.theme} />
                <span className="flex items-center justify-between px-1 pb-0.5 text-sm text-fg-1">
                  {t(`settingsMenu.themes.${v}`)}
                  {active && <Check size={14} className="text-ok" aria-hidden />}
                </span>
              </button>
            );
          })}
        </div>
      </Row>
      <Row
        label={t('settings.appearance.language')}
        control={
          <Segmented
            label={t('settings.appearance.language')}
            value={language}
            onChange={(v) => void i18n.changeLanguage(v)}
            options={LANGUAGES.map((l) => ({ value: l, label: t(`settingsMenu.languages.${l}`) }))}
          />
        }
      />
      <Row
        label={t('settings.appearance.motion')}
        hint={
          <>
            {t('settings.appearance.motionHint')}{' '}
            {motionPref.setting === 'system' &&
              t('settings.appearance.motionSystem', {
                value: motionPref.systemReduced ? t('settings.appearance.systemReduced') : t('settings.appearance.systemFull'),
              })}
          </>
        }
        control={
          <Segmented
            label={t('settings.appearance.motion')}
            value={motionPref.setting}
            onChange={motionPref.setSetting}
            options={MOTIONS.map((m) => ({ value: m, label: t(`settingsMenu.motions.${m}`) }))}
          />
        }
      />
    </Section>
  );
}

/**
 * A miniature window. Tokens only: the dark/light surfaces are taken from the
 * current theme's extremes (bg / fg), so both previews read right in either theme.
 */
function ThemePreview({ variant, current }: { variant: ThemeSetting; current: ResolvedTheme }) {
  const darkSurface = current === 'dark' ? 'var(--bg-0)' : 'var(--fg-1)';
  const lightSurface = current === 'dark' ? 'var(--fg-1)' : 'var(--bg-1)';
  const pane = (dark: boolean) => (
    <div className="flex h-full flex-1 flex-col gap-1.5 p-2" style={{ background: dark ? darkSurface : lightSurface }}>
      <span className="h-1.5 w-8 rounded-full" style={{ background: dark ? lightSurface : darkSurface, opacity: 0.55 }} />
      <span className="mt-auto flex items-center gap-1">
        <span className="h-1 flex-1 rounded-full bg-accent" />
        <span className="size-2.5 rounded-[3px]" style={{ background: dark ? lightSurface : darkSurface, opacity: 0.3 }} />
      </span>
      <span className="h-1 w-3/4 rounded-full" style={{ background: dark ? lightSurface : darkSurface, opacity: 0.25 }} />
    </div>
  );
  return (
    <div aria-hidden className="flex h-16 overflow-hidden rounded-sm border border-border-1">
      {variant === 'system' ? (
        <>
          {pane(true)}
          {pane(false)}
        </>
      ) : (
        pane(variant === 'dark')
      )}
    </div>
  );
}
