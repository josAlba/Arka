import { describe, expect, it } from 'vitest';
import {
  appNavigateFromBackend,
  appNotificationFromBackend,
  exportConfigToBackend,
  importPreviewFromBackend,
  importResultFromBackend,
  integrityFromBackend,
  notificationTargetFromBackend,
  rebuildPreviewFromBackend,
} from './ops';

describe('operations mappers', () => {
  it('maps notifications and their targets, dropping what the UI does not know', () => {
    expect(appNotificationFromBackend({ kind: 'runFailed', level: 'error', title: 'T', body: 'B', target: { kind: 'run', runId: 'r1' } })).toEqual({
      kind: 'runFailed',
      level: 'error',
      title: 'T',
      body: 'B',
      target: { kind: 'run', runId: 'r1' },
    });
    expect(appNotificationFromBackend({ kind: 'containerDown', level: 'warn', title: '', body: '', target: null })).toBeNull();
    expect(notificationTargetFromBackend({ kind: 'version' })).toBeNull();
    expect(notificationTargetFromBackend({ kind: 'settings' })).toEqual({ kind: 'settings' });
    expect(appNavigateFromBackend({ target: { kind: 'restore', restoreId: 'x' } })).toEqual({ target: { kind: 'restore', restoreId: 'x' } });
  });

  it('maps verification, rebuild and import results', () => {
    expect(integrityFromBackend({ versionId: 'v', status: 'corrupt', index: 'repaired', checkedAt: 'now' })).toEqual({ versionId: 'v', status: 'corrupt', index: 'repaired', checkedAt: 'now' });
    expect(integrityFromBackend({ versionId: 'v', status: '??', index: '??', checkedAt: 'now' }).index).toBe('absent');
    const entry = { file: 'a/b/c.zip', planName: null, serverName: null, createdAt: null, storedBytes: 1, source: 'index' };
    expect(rebuildPreviewFromBackend({ scanned: 1, unchanged: 0, toAdd: [entry], toMarkMissing: [], toRecover: [], unassigned: [], unreadable: [] }).toAdd[0]?.source).toBe('index');
    const preview = importPreviewFromBackend({
      formatVersion: 1,
      exportedAt: null,
      appVersion: '0.1.0',
      encrypted: true,
      needsPassword: true,
      items: [
        { key: 'server:s', kind: 'server', name: 'web', parent: null, status: 'conflict', existing: 'web', reason: null, secrets: 2 },
        { key: 'destination:d', kind: 'destination', name: 'NAS', parent: null, status: 'new', existing: null, reason: null, secrets: 1 },
      ],
      counts: { new: 0, conflicts: 1, invalid: 0 },
    });
    expect(preview.items[0]?.status).toBe('conflict');
    expect(preview.items[1]?.kind).toBe('destination');
    const tally = { created: 1, replaced: 0, copied: 0, skipped: 0 };
    const result = importResultFromBackend({
      groups: tally,
      servers: tally,
      destinations: tally,
      tasks: tally,
      settings: false,
      images: 0,
      pausedTasks: 1,
      missingSecrets: [{ server: 'web', access: 'mysql' }, { server: 'x', access: 'docker' }],
      missingDestinationSecrets: ['NAS'],
    });
    expect(result.missingSecrets).toEqual([{ server: 'web', access: 'mysql' }]);
    expect(result.missingDestinationSecrets).toEqual(['NAS']);
    expect(result.destinations).toEqual(tally);
  });

  it('never sends a password with "No incluir"', () => {
    const selection = { all: true, groupIds: [], serverIds: [], planIds: [], settings: true };
    expect(exportConfigToBackend({ selection, secrets: { mode: 'exclude' } }).secrets).toEqual({ mode: 'exclude' });
    expect(exportConfigToBackend({ selection, secrets: { mode: 'encrypt', password: 'p4ssw0rd!' } }).secrets).toEqual({ mode: 'encrypt', password: 'p4ssw0rd!' });
  });
});
