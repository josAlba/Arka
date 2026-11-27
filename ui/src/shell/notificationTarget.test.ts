import { describe, expect, it } from 'vitest';
import { useRoute } from '@/app/router';
import { useAlertsUi } from '@/features/alerts/store';
import { openNotificationTarget } from './notificationTarget';

describe('openNotificationTarget', () => {
  it('an alert target opens the notification centre focused on it', () => {
    useAlertsUi.getState().setPanelOpen(true);
    openNotificationTarget({ kind: 'alert', alertId: 'alert-7' });
    expect(useRoute.getState().route).toBe('notifications');
    expect(useAlertsUi.getState().focusId).toBe('alert-7');
    expect(useAlertsUi.getState().panelOpen).toBe(false);
  });
});
