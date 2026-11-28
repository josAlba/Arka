/**
 * Ajustes → Segundo plano (SDD §14.4, §14.15): start with the system (labelled per OS, read
 * from the plugin and never from a cached copy; if the system does not allow it, the reason
 * shows inline and the switch stays as it is), what opens at login (only the icon or the
 * window too), the Dock on macOS and, on Windows and Linux, how to keep the icon in sight.
 */
import { AlertTriangle, Info } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Segmented, Switch } from '@/design-system/primitives';
import type { DockIcon, SettingsDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useUpdateSettings } from '@/lib/ipc';
import { platform, type Platform } from '@/lib/platform';
import { backgroundKeys } from '../model/background';
import type { useSaveSettings } from '../hooks/useSaveSettings';
import { Row, Section } from './Section';

type Saver = ReturnType<typeof useSaveSettings>;

export function BackgroundSection({ settings, saver, os = platform }: { settings: SettingsDto; saver: Saver; os?: Platform }) {
  const { t } = useTranslation('tray');
  const { t: tt } = useTranslation();
  const keys = backgroundKeys(os);
  const update = useUpdateSettings();
  const [failure, setFailure] = useState<string | null>(null);
  const blocked = settings.launchAtLoginError ?? failure;
  const openWindow = settings.openWindowAtLogin ?? false;
  const dock: DockIcon = settings.dockIcon ?? 'whileWindowOpen';

  const setLogin = (enabled: boolean) => {
    setFailure(null);
    // The switch keeps the real state: it only moves when the plugin answers.
    update.mutate({ launchAtLogin: enabled }, { onError: (e) => setFailure(errorText(tt, e)) });
  };

  return (
    <Section id="background" title={tt('settings.sections.background')}>
      <Row
        label={t(keys.login)}
        hint={
          <>
            <span>{t(keys.loginHint)}</span>
            {blocked && (
              <span role="alert" data-testid="login-item-error" className="mt-1 flex items-start gap-1.5 text-warn">
                <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden />
                {t('settings.loginError', { reason: blocked })}
              </span>
            )}
          </>
        }
        control={
          <Switch
            checked={settings.launchAtLogin}
            disabled={settings.launchAtLoginError !== undefined || update.isPending}
            label={t(keys.login)}
            onCheckedChange={setLogin}
          />
        }
      />
      <Row
        label={t('settings.openAtLogin')}
        hint={t('settings.openAtLoginHint')}
        control={
          <Segmented<'background' | 'window'>
            size="sm"
            label={t('settings.openAtLogin')}
            value={openWindow ? 'window' : 'background'}
            onChange={(v) => saver.save({ openWindowAtLogin: v === 'window' })}
            options={[
              { value: 'background', label: t('settings.openOptions.background'), disabled: !settings.launchAtLogin },
              { value: 'window', label: t('settings.openOptions.window'), disabled: !settings.launchAtLogin },
            ]}
          />
        }
      />
      {keys.os === 'macos' && (
        <Row
          label={t('settings.dock')}
          hint={t('settings.dockHint')}
          control={
            <Segmented<DockIcon>
              size="sm"
              label={t('settings.dock')}
              value={dock}
              onChange={(v) => saver.save({ dockIcon: v })}
              options={[
                { value: 'whileWindowOpen', label: t('settings.dockOptions.whileWindowOpen') },
                { value: 'always', label: t('settings.dockOptions.always') },
              ]}
            />
          }
        />
      )}
      <div className="flex flex-col gap-2 px-4 py-3 text-xs text-fg-2" data-testid="background-notes">
        <p className="flex items-start gap-2">
          <Info size={13} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
          {t(keys.closeNote)}
        </p>
        {keys.os === 'windows' && (
          <p className="flex items-start gap-2" data-testid="windows-pin">
            <Info size={13} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
            {t('settings.windowsPin')}
          </p>
        )}
        {keys.os === 'linux' && (
          <p className="flex items-start gap-2">
            <Info size={13} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
            {t('settings.linuxTray')}
          </p>
        )}
      </div>
    </Section>
  );
}
