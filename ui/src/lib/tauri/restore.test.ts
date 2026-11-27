/** `TauriBackend` restores over a mocked IPC: which commands each call sends and with what. */
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { afterEach, describe, expect, it } from 'vitest';
import { errorCode } from '@/lib/errors';
import { createTauriBackend } from './backend';

type Args = Record<string, unknown> | undefined;
let calls: [string, Args][] = [];

function serve(handlers: Record<string, (args: Args) => unknown>) {
  calls = [];
  mockIPC((cmd, args) => {
    if (cmd.startsWith('plugin:event|')) return undefined;
    calls.push([cmd, args as Args]);
    const h = handlers[cmd];
    return h ? h(args as Args) : null;
  });
}

afterEach(() => clearMocks());

describe('TauriBackend · restores', () => {
  it('getRestorePlan sends the server and the instant', async () => {
    serve({ get_restore_plan: () => ({ serverId: 's', serverName: 'web-01', at: 'x', lanes: [], gapSeconds: null, gapWarning: false }) });
    const plan = await createTauriBackend().getRestorePlan('s');
    expect(calls).toEqual([['get_restore_plan', { input: { serverId: 's', at: null } }]]);
    expect(plan).toEqual({ serverId: 's', serverName: 'web-01', at: 'x', lanes: [], gapWarning: false });
  });

  it('getVersionContents asks one folder', async () => {
    serve({ get_version_contents: () => ({ versionId: 'v', kind: 'files', database: null, tables: [], dir: 'src', entries: [], totalFiles: 0, totalBytes: 0 }) });
    await createTauriBackend().getVersionContents('v', 'src');
    expect(calls[0]).toEqual(['get_version_contents', { input: { versionId: 'v', dir: 'src' } }]);
  });

  it('startRestore and cancelRestore', async () => {
    serve({ start_restore: () => 'rst-1' });
    const backend = createTauriBackend();
    const id = await backend.startRestore({
      items: [{ versionId: 'v', target: { kind: 'localFolder', path: '/tmp/x', conflict: 'skip', subset: [] } }],
      safetyBackup: true,
    });
    expect(id).toBe('rst-1');
    expect(calls[0]).toEqual([
      'start_restore',
      { input: { items: [{ versionId: 'v', target: { kind: 'localFolder', path: '/tmp/x', conflict: 'skip', subset: [] } }], pointInTime: null, safetyBackup: true } },
    ]);
    serve({});
    await backend.cancelRestore('rst-1');
    expect(calls[0]).toEqual(['cancel_restore', { restoreId: 'rst-1' }]);
  });

  it('listRestores maps the UI window to a backend page', async () => {
    serve({ list_restores: () => ({ items: [], total: 0, page: 1, pageSize: 50 }) });
    const page = await createTauriBackend().listRestores({ serverId: 's' }, { offset: 50, limit: 50 });
    expect(calls[0]).toEqual(['list_restores', { input: { serverId: 's', page: 1, pageSize: 50 } }]);
    expect(page).toEqual({ items: [], total: 0, offset: 50 });
  });

  it('errors become BackendError codes', async () => {
    serve({
      preview_restore: () => {
        throw { code: 'validation', messageKey: 'errors.validation.restoreNotConfirmed', details: 'confirm' };
      },
    });
    await expect(createTauriBackend().previewRestore({ items: [], safetyBackup: false })).rejects.toSatisfy((e) => errorCode(e) === 'invalid_input');
  });
});
