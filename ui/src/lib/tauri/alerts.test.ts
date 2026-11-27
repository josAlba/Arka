import { describe, expect, it } from 'vitest';
import { notificationTargetFromBackend } from './mappers/ops';
import { settingsPatchToBackend } from './mappers/settings';

describe('G-alerts mappers', () => {
  it('a notification may lead to an alert of the centre', () => {
    expect(notificationTargetFromBackend({ kind: 'alert', alertId: 'a1' })).toEqual({ kind: 'alert', alertId: 'a1' });
    expect(notificationTargetFromBackend({ kind: 'alert' })).toBeNull();
  });

  it('the global thresholds travel in UpdateSettings', () => {
    const space = { lowPercent: 20, lowBytes: 10_000_000_000, criticalPercent: 5, criticalBytes: 1_000_000_000 };
    const edit = settingsPatchToBackend({ space }, { defaultStagingDir: '/s' });
    expect(edit.update?.space).toEqual(space);
    expect(settingsPatchToBackend({}, { defaultStagingDir: '/s' }).update).toBeNull();
  });
});
