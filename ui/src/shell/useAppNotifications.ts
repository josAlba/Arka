/**
 * `app://notification` → a toast with "Ver" (the system notification is the
 * backend's), and `app://navigate` (a click on a system notification) → the detail.
 * Failed copies already have their own toast (`Toaster`), and successes speak
 * through the schematic, so those two kinds are not toasted again.
 */
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import type { Tone } from '@/design-system/tone';
import type { AppNotificationPayload } from '@/lib/contracts-ops';
import { getBackend } from '@/lib/ipc';
import { openNotificationTarget } from './notificationTarget';
import { useToasts } from './toasts';

const TONE: Record<AppNotificationPayload['level'], Tone> = { error: 'err', warn: 'warn', info: 'info' };
const SILENT: ReadonlySet<AppNotificationPayload['kind']> = new Set(['runFailed', 'runSucceeded']);

export function useAppNotifications(): void {
  const { t } = useTranslation();
  const push = useToasts((s) => s.push);
  useEffect(() => {
    const backend = getBackend();
    const offs = [
      backend.onAppNotification((n) => {
        if (SILENT.has(n.kind)) return;
        const target = n.target;
        push({
          tone: TONE[n.level],
          text: n.body ? `${n.title}: ${n.body}` : n.title,
          ...(target ? { action: { label: t('ops.notifications.view'), run: () => openNotificationTarget(target) } } : {}),
        });
      }),
      backend.onAppNavigate((e) => openNotificationTarget(e.target)),
    ];
    return () => offs.forEach((off) => off());
  }, [push, t]);
}
