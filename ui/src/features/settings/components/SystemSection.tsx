import { useTranslation } from 'react-i18next';
import { Switch } from '@/design-system/primitives';
import type { SettingsDto } from '@/lib/contracts';
import { NOTIFICATION_KINDS } from '@/lib/contracts-ops';
import { useCapabilities } from '@/lib/ipc';
import type { useSaveSettings } from '../hooks/useSaveSettings';
import { ComingSoon } from './ComingSoon';
import { Row, Section } from './Section';
import { WebhookField } from './WebhookField';

type Saver = ReturnType<typeof useSaveSettings>;

export function SystemSection({ settings, saver }: { settings: SettingsDto; saver: Saver }) {
  const { t } = useTranslation();
  // Without backend support the switches stay off and disabled (nothing is stored).
  const notifications = useCapabilities().notifications ? settings.notifications : undefined;
  return (
    <Section id="system" title={t('settings.sections.system')}>
      {/* Starting with the system lives in "Segundo plano" (BackgroundSection). */}
      <Row
        label={
          <span className="inline-flex items-center gap-2">
            {t('settings.system.notifications')}
            {!notifications && <ComingSoon />}
          </span>
        }
        hint={t('ops.notifications.hint')}
        stacked
      >
        <ul className="mt-1 flex flex-col" data-testid="notification-kinds">
          {NOTIFICATION_KINDS.map((k) => (
            <li key={k} className="flex h-9 items-center justify-between gap-4">
              <span className={notifications ? 'text-sm text-fg-2' : 'text-sm text-fg-3'}>{t(`ops.notifications.kinds.${k}`)}</span>
              <Switch
                checked={notifications?.[k] ?? false}
                disabled={!notifications}
                label={t(`ops.notifications.kinds.${k}`)}
                onCheckedChange={(v) => notifications && saver.save({ notifications: { ...notifications, [k]: v } })}
              />
            </li>
          ))}
        </ul>
      </Row>
      {notifications && (
        <Row label={t('ops.notifications.webhook')} hint={t('ops.notifications.webhookHint')} stacked>
          <WebhookField stored={notifications.webhook} />
        </Row>
      )}
    </Section>
  );
}
