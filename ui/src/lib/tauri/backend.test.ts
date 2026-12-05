/**
 * `TauriBackend` over a mocked IPC (`@tauri-apps/api/mocks`) that answers with
 * the REAL responses of `__fixtures__/responses.json`: which commands each UI
 * call sends, with which arguments, and what the screens get back.
 */
import { clearMocks, mockConvertFileSrc, mockIPC } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BackendError, errorCode } from '@/lib/errors';
import { selectBackendKind, type Backend } from '@/lib/ipc';
import { responses as r } from './__fixtures__/responses';
import { createTauriBackend } from './backend';
import { newerVersionFirst } from './mappers';
import { isTauri } from '.';

type Args = Record<string, unknown> | undefined;
type Handler = (args: Args) => unknown;

const PLAN = r.getPlan.id;
const SERVER = r.getServer.summary.id;

/** Default answers: the real fixture of each query. */
const DEFAULTS: Record<string, Handler> = {
  get_schematic: () => r.getSchematic,
  list_plans: () => r.listPlans,
  get_plan: () => r.getPlan,
  get_plan_detail: () => r.getPlanDetail,
  list_servers: () => r.listServers,
  get_server: () => r.getServer,
  get_settings: () => r.getSettings,
  get_verification_status: () => ({ ...r.getSettings.verification, lastPassAt: null, nextPassAt: null, running: false, checked: 0, total: 0 }),
  get_launch_at_login: () => false,
  get_app_info: () => r.getAppInfo,
  get_diagnostics: () => r.getDiagnostics,
  get_run_detail: () => r.getRunDetail,
  list_versions: () => r.listVersions,
  list_activity: () => r.listActivity,
  list_run_outcomes: () => r.listRunOutcomes,
  browse_source: () => r.browseSource,
  preview_file_selection: () => r.previewFileSelection,
  preview_schedule: () => r.previewScheduleCron,
  preview_retention: () => r.previewRetention,
  test_access: () => r.testAccess,
  list_server_groups: () => r.listServerGroups,
};

let calls: [string, Args][];
let backend: Backend;

function serve(overrides: Record<string, Handler> = {}, options?: { shouldMockEvents?: boolean }) {
  const handlers = { ...DEFAULTS, ...overrides };
  mockIPC((cmd, args) => {
    if (cmd.startsWith('plugin:event|')) return undefined;
    calls.push([cmd, args as Args]);
    const handler = handlers[cmd];
    return handler ? handler(args as Args) : null;
  }, options);
}

const sent = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, a]) => a);
const commandsSent = () => calls.map(([c]) => c);
const ipcError = (code: string, messageKey: string, details = '') => Promise.reject({ code, messageKey, details });

beforeEach(() => {
  calls = [];
  serve();
  backend = createTauriBackend();
});

afterEach(() => clearMocks());

describe('backend selection', () => {
  it('uses Tauri inside the webview, the mock in a browser, and obeys VITE_BACKEND', () => {
    expect(selectBackendKind(undefined, true)).toBe('tauri');
    expect(selectBackendKind(undefined, false)).toBe('mock');
    expect(selectBackendKind('mock', true)).toBe('mock');
    expect(selectBackendKind('tauri', false)).toBe('tauri');
    expect(selectBackendKind('nope', false)).toBe('mock');
  });
  it('detects the Tauri webview by its injected internals', () => {
    expect(isTauri()).toBe(true); // mockIPC installs them
    clearMocks();
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
    expect(isTauri()).toBe(false);
  });
});

describe('queries', () => {
  it('getSchematic and getPlanDetail', async () => {
    const s = await backend.getSchematic();
    expect(s.resources[0]?.id).toBe(PLAN);
    const d = await backend.getPlanDetail(PLAN);
    expect(sent('get_plan_detail')).toEqual([{ planId: PLAN }]);
    expect(d.versions).toHaveLength(2);
  });

  it('listPlans joins ListPlans (with definitions) and the schematic: no GetPlan per task', async () => {
    const plans = await backend.listPlans();
    expect(sent('list_plans')).toEqual([{ serverId: null, groupId: null }]);
    expect(sent('get_plan')).toEqual([]);
    expect(plans).toHaveLength(1);
    expect(plans[0]).toMatchObject({
      id: PLAN,
      serverName: 'mac-local',
      groupId: r.listServerGroups[0]?.id,
      itemCount: 4,
      sizeBytes: 19_296,
      retention: { keepLast: 7, minKeep: 1 },
    });
  });

  it('listPlans falls back to GetPlan for a summary without its definition', async () => {
    serve({ list_plans: () => r.listPlans.map((p) => ({ ...p, definition: null })) });
    const plans = await backend.listPlans();
    expect(sent('get_plan')).toEqual([{ planId: PLAN }]);
    expect(plans[0]).toMatchObject({ id: PLAN, retention: { keepLast: 7, minKeep: 1 } });
  });

  it('listServers uses the access details of ListServers and the task ids of ListPlans', async () => {
    const servers = await backend.listServers();
    expect(sent('list_servers')).toEqual([{ groupId: null }]);
    expect(sent('get_server')).toEqual([]);
    expect(servers[0]).toMatchObject({
      id: SERVER,
      groupId: r.listServerGroups[0]?.id,
      accessConfigs: [{ kind: 'local' }],
      planIds: [PLAN],
    });
  });

  it('listServers falls back to GetServer for a summary without access details', async () => {
    serve({ list_servers: () => r.listServers.map((s) => ({ ...s, accessDetails: null })) });
    const servers = await backend.listServers();
    expect(sent('get_server')).toEqual([{ serverId: SERVER }]);
    expect(servers[0]).toMatchObject({ id: SERVER, accessConfigs: [{ kind: 'local' }], planIds: [PLAN] });
  });

  it('listServerGroups and the group of every server in the schematic', async () => {
    const groups = await backend.listServerGroups();
    expect(groups).toEqual(r.listServerGroups);
    const s = await backend.getSchematic();
    expect(s.groups?.[0]?.name).toBe('Producción');
    expect(s.servers[0]?.groupId).toBe(groups[0]?.id);
  });

  it('getSettings joins the settings, the login item and the default staging', async () => {
    const s = await backend.getSettings();
    expect(s.stagingPath).toBe(r.getAppInfo.defaultStagingDir);
    expect(s.launchAtLogin).toBe(false);
    // Notifications from the settings, the verification joined with its status.
    expect(s.notifications?.runFailed).toBe(true);
    expect(s.notifications?.webhook).toBeNull();
    expect(s.verification?.everyDays).toBe(7);
    expect(s.verification?.running).toBe(false);
    await backend.getSettings();
    expect(sent('get_app_info')).toHaveLength(1); // cached
  });

  it('getDiagnostics and getRunDetail', async () => {
    expect((await backend.getDiagnostics()).appVersion).toBe(r.getAppInfo.version);
    const run = await backend.getRunDetail('r1');
    expect(sent('get_run_detail')).toEqual([{ runId: 'r1' }]);
    expect(run.state).toBe('succeeded');
  });

  it('listVersions: one aligned page is one call', async () => {
    const page = await backend.listVersions({ planIds: [PLAN], statuses: ['available'] }, { offset: 200, limit: 200 });
    expect(sent('list_versions')).toEqual([
      {
        filter: { serverId: null, groupId: null, planId: PLAN, kind: null, statuses: ['available'], pinnedOnly: false, from: null, to: null, search: null },
        page: { page: 1, pageSize: 200 },
      },
    ]);
    expect(page.items).toHaveLength(2);
  });

  it('listVersions: several servers are merged newest first', async () => {
    const [newer, older] = r.listVersions.items;
    serve({
      list_versions: (args) => {
        const f = (args as { filter: { serverId: string } }).filter;
        return f.serverId === 'a' ? { items: [older], total: 1, page: 0, pageSize: 500 } : { items: [newer], total: 3, page: 0, pageSize: 500 };
      },
    });
    const page = await backend.listVersions({ serverIds: ['a', 'b'] }, { offset: 0, limit: 200 });
    expect(sent('list_versions').map((a) => (a as { filter: { serverId: string } }).filter.serverId)).toEqual(['a', 'b']);
    expect(page.total).toBe(4);
    expect(page.items).toHaveLength(2);
    expect(page.items).toEqual([...page.items].sort(newerVersionFirst));
  });

  it('listVersions and listActivity: one query per group', async () => {
    await backend.listVersions({ groupIds: ['g1', 'ungrouped'] }, { offset: 0, limit: 200 });
    expect(sent('list_versions').map((a) => (a as { filter: { groupId: string } }).filter.groupId)).toEqual(['g1', 'ungrouped']);
    await backend.listActivity({ groupIds: ['g1'] }, null, 200);
    expect(sent('list_activity')[0]).toMatchObject({ filter: { groupId: 'g1' } });
  });

  it('listActivity sends the minimum level and the cursor', async () => {
    const cursor = { ts: '2026-11-28T19:40:23Z', id: 32 };
    await backend.listActivity({ levels: ['warn', 'error'], categories: ['run'] }, cursor, 200);
    expect(sent('list_activity')[0]).toMatchObject({ filter: { minLevel: 'warn', categories: ['run'] }, page: { limit: 200, cursor } });
  });

  it('browse and file selection', async () => {
    const b = await backend.browseSource({ serverId: SERVER, access: 'local', path: '/tmp' });
    expect(sent('browse_source')).toEqual([{ input: { serverId: SERVER, access: 'local', database: null, path: '/tmp' } }]);
    expect(b.kind).toBe('directory');
    const sel = await backend.previewFileSelection({ serverId: SERVER, access: 'local', root: '/tmp', include: [], exclude: [] });
    expect(sel.files).toBe(4);
  });
});

describe('previews', () => {
  it('previewSchedule returns the next fires; manual and invalid ones have none', async () => {
    expect(await backend.previewSchedule({ kind: 'cron', expression: '15 3 * * 1,3,5' })).toEqual(r.previewScheduleCron.nextRuns);
    expect(sent('preview_schedule')).toEqual([{ schedule: { type: 'cron', expr: '15 3 * * 1,3,5' }, count: 5 }]);
    expect(await backend.previewSchedule({ kind: 'manual' })).toEqual([]);
    serve({ preview_schedule: () => ipcError('validation', 'errors.validation.scheduleTooFrequent', 'too frequent') });
    expect(await backend.previewSchedule({ kind: 'cron', expression: '* * * * *' })).toEqual([]);
  });

  it('previewRetention simulates 90 days client-side and, editing, adds the real impact', async () => {
    const policy = { keepLast: 1, minKeep: 1 };
    const fresh = await backend.previewRetention({ policy, schedule: { kind: 'cron', expression: '0 3 * * *' } });
    expect(sent('preview_retention')).toEqual([]);
    expect(fresh.points.length).toBeGreaterThan(80);
    expect(fresh.keptCount).toBe(1);
    expect(fresh.current).toBeUndefined();

    const editing = await backend.previewRetention({ policy, schedule: { kind: 'cron', expression: '0 3 * * *' }, planId: PLAN });
    expect(sent('preview_retention')).toEqual([{ planId: PLAN, retention: { keepLast: 1, keepWithinDays: null, gfs: null, maxTotalBytes: null, minKeep: 1 } }]);
    expect(editing.current).toEqual({ deleteCount: r.previewRetention.deletedCount, freedBytes: r.previewRetention.deletedBytes, keepCount: r.previewRetention.keptCount });
    // The real versions size the simulation.
    const newest = r.previewRetention.items[0]?.storedSize ?? 0;
    expect(Math.abs((editing.points.at(-1)?.bytes ?? 0) - newest)).toBeLessThanOrEqual(newest * 0.01);
  });
});

describe('commands', () => {
  it('simple commands map to their IPC command', async () => {
    expect(await backend.runPlanNow(PLAN)).toBeNull(); // the mock answers null
    await backend.cancelRun('r1');
    await backend.setPlanEnabled(PLAN, false);
    await backend.setPlanEnabled(PLAN, true);
    await backend.pinVersion('v1', true);
    await backend.pinVersion('v1', false);
    await backend.deleteVersion('v1');
    await backend.revealInFinder('v1');
    await backend.duplicatePlan(PLAN);
    await backend.deletePlan(PLAN);
    await backend.changeRetention(PLAN, { keepLast: 3, minKeep: 1 });
    expect(commandsSent()).toEqual([
      'run_plan_now',
      'cancel_run',
      'disable_plan',
      'enable_plan',
      'pin_version',
      'unpin_version',
      'delete_version',
      'reveal_in_finder',
      'duplicate_plan',
      'delete_plan',
      'change_retention',
    ]);
    expect(sent('reveal_in_finder')).toEqual([{ versionId: 'v1' }]);
  });

  it('createPlan creates a paused task paused, in one command', async () => {
    serve({ create_plan: () => 'p-new' });
    const id = await backend.createPlan({
      name: 'site',
      serverId: SERVER,
      source: { kind: 'files', access: 'local', root: '/tmp/site', include: [], exclude: [], followSymlinks: false, preserveMetadata: true },
      schedule: { kind: 'manual' },
      retention: { keepLast: 3, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: false,
    });
    expect(id).toBe('p-new');
    expect(commandsSent()).toEqual(['create_plan']);
    expect(sent('create_plan')[0]).toMatchObject({
      input: { serverId: SERVER, enabled: false, schedule: { type: 'manual' }, source: { kind: 'files', root: '/tmp/site' } },
    });
  });

  it('updatePlan sends only what changed', async () => {
    await backend.updatePlan(PLAN, {
      name: 'site',
      schedule: { kind: 'cron', expression: '15 3 * * 1,3,5' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: true,
    });
    expect(commandsSent()).toEqual(['get_plan']);
    calls = [];
    await backend.updatePlan(PLAN, {
      name: 'web',
      schedule: { kind: 'cron', expression: '15 3 * * 1,3,5' },
      retention: { keepLast: 3, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: false,
    });
    expect(commandsSent()).toEqual(['get_plan', 'update_plan', 'change_retention', 'disable_plan']);
    expect(sent('update_plan')).toEqual([{ input: { planId: PLAN, name: 'web' } }]);
  });

  it('registerServer and updateServer (add → update → remove)', async () => {
    serve({ register_server: () => 's-new' });
    expect(await backend.registerServer({ name: 'db', host: '10.0.0.9', accesses: [{ kind: 'mysql', port: 3306, user: 'root', tls: 'preferred', password: 'pw' }] })).toBe('s-new');
    expect(sent('register_server')).toEqual([
      {
        input: {
          name: 'db',
          host: '10.0.0.9',
          tags: [],
          accesses: [{ kind: 'mysql', port: 3306, user: 'root', password: 'pw', tls: 'preferred', tunnel: null }],
          groupId: null,
        },
      },
    ]);
    calls = [];
    await backend.updateServer(SERVER, { name: 'mac', host: 'localhost', accesses: [{ kind: 'sftp', port: 22, user: 'u', auth: 'password', password: 'x' }] });
    expect(commandsSent()).toEqual(['get_server', 'add_access', 'update_server', 'remove_access']);
    expect(sent('remove_access')).toEqual([{ serverId: SERVER, kind: 'local' }]);
    expect(sent('update_server')).toEqual([{ input: { serverId: SERVER, name: 'mac', host: 'localhost', tags: [], accesses: [] } }]);
    calls = [];
    await backend.updateServer(SERVER, { name: 'mac-local', host: 'localhost', accesses: [{ kind: 'local' }], groupId: null });
    expect(commandsSent()).toEqual(['get_server', 'update_server', 'move_server_to_group']);
    expect(sent('move_server_to_group')).toEqual([{ serverId: SERVER, groupId: null }]);
  });

  it('server group commands', async () => {
    serve({ create_server_group: () => 'g-new', run_server_group_now: () => ({ queued: ['r1', 'r2'], alreadyRunning: 1, offline: 0 }) });
    expect(await backend.createServerGroup('  Staging ', { kind: 'palette', color: 'identity-5' })).toBe('g-new');
    await backend.renameServerGroup('g1', 'Prod ');
    await backend.setServerGroupAppearance('g1', { color: { kind: 'custom', hue: 230 } });
    await backend.reorderServerGroups(['g2', 'g1']);
    await backend.moveServerToGroup(SERVER, 'g1');
    expect(await backend.runServerGroupNow('g1')).toEqual({ queued: 2, alreadyRunning: 1, offline: 0 });
    await backend.setServerGroupPlansEnabled('g1', false);
    await backend.setServerGroupPlansEnabled('g1', true);
    await backend.deleteServerGroup('g1');
    expect(commandsSent()).toEqual([
      'create_server_group',
      'rename_server_group',
      'set_server_group_appearance',
      'reorder_server_groups',
      'move_server_to_group',
      'run_server_group_now',
      'disable_server_group_plans',
      'enable_server_group_plans',
      'delete_server_group',
    ]);
    expect(sent('create_server_group')).toEqual([{ name: 'Staging', color: { kind: 'palette', color: 'identity-5' } }]);
    expect(sent('set_server_group_appearance')).toEqual([{ groupId: 'g1', appearance: { color: { kind: 'custom', hue: 230 }, icon: null } }]);
    expect(sent('rename_server_group')).toEqual([{ groupId: 'g1', name: 'Prod' }]);
    expect(sent('reorder_server_groups')).toEqual([{ groupIds: ['g2', 'g1'] }]);
  });

  it('appearance: setServerAppearance, uploadImage (base64) and the arka-image URL', async () => {
    serve({ upload_image: () => ({ id: 'img-1', size: 256, bytes: 1234 }) });
    await backend.setServerAppearance(SERVER, { icon: { kind: 'library', key: 'store' } });
    expect(sent('set_server_appearance')).toEqual([{ serverId: SERVER, appearance: { color: null, icon: { kind: 'library', key: 'store' } } }]);
    const png = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    expect(await backend.uploadImage(png)).toEqual({ id: 'img-1', size: 256, bytes: 1234 });
    expect(sent('upload_image')).toEqual([{ dataBase64: 'iVBORw0KGgo=' }]);
    mockConvertFileSrc('macos');
    expect(backend.imageUrl('img-1')).toBe('arka-image://localhost/img-1');
    serve({ upload_image: () => ipcError('validation', 'errors.validation.unsupportedImage', 'unsupported image format: svg') });
    expect(errorCode(await backend.uploadImage(png).catch((e: unknown) => e))).toBe('image_unsupported');
  });

  it('removeServer rejects with the code the UI knows', async () => {
    serve({ remove_server: () => Promise.reject(r.errors.serverHasPlans) });
    const error = await backend.removeServer(SERVER).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(BackendError);
    expect(errorCode(error)).toBe('server_has_plans');
  });

  it('testAccess needs a saved server and maps connector failures to a result', async () => {
    await expect(backend.testAccess({ host: 'h', access: { kind: 'local' } })).rejects.toThrow('access_not_saved');
    expect(await backend.testAccess({ serverId: SERVER, host: 'localhost', access: { kind: 'local' } })).toEqual({ ok: true, authenticated: true, latencyMs: 0 });
    expect(sent('test_access')).toEqual([{ serverId: SERVER, kind: 'local' }]);
    serve({ test_access: () => ipcError('connector', 'errors.connector', 'connector error AuthFailed: Access denied') });
    expect(await backend.testAccess({ serverId: SERVER, host: 'h', access: { kind: 'mysql', port: 3306, user: 'u', tls: 'preferred' } })).toEqual({
      ok: false,
      error: { code: 'auth', message: 'Access denied' },
    });
    serve({ test_access: () => ipcError('validation', 'errors.validation.accessNotFound') });
    await expect(backend.testAccess({ serverId: SERVER, host: 'h', access: { kind: 'local' } })).rejects.toThrow('access_missing');
  });

  it('testAccess of SFTP compares the presented key with the trusted one', async () => {
    const FP = 'SHA256:new';
    serve({
      get_server: () => ({ ...r.getServer, accesses: [{ kind: 'sftp', port: 22, user: 'u', authMethod: 'password', hostKey: 'SHA256:old' }] }),
      test_access: () => ({ kind: 'sftp', latencyMs: 3, serverVersion: 'OpenSSH_9.6', hostKey: FP, hostKeyTrusted: false, authenticated: true }),
    });
    const res = await backend.testAccess({ serverId: SERVER, host: 'h', access: { kind: 'sftp', port: 22, user: 'u', auth: 'password' } });
    expect(res.hostKey).toEqual({ subject: 'ssh', fingerprint: FP, trusted: false, changed: true });
    await backend.trustHostKey({ serverId: SERVER, host: 'h', port: 22, fingerprint: FP });
    await backend.trustHostKey({ serverId: SERVER, host: 'bastion', port: 22, fingerprint: FP, access: 'postgres' });
    await backend.trustHostKey({ serverId: SERVER, host: 'sftp-bastion', port: 2222, fingerprint: FP, jump: true });
    expect(sent('trust_host_key')).toEqual([
      { serverId: SERVER, fingerprint: FP, kind: null, jump: false },
      { serverId: SERVER, fingerprint: FP, kind: 'postgres', jump: false },
      { serverId: SERVER, fingerprint: FP, kind: null, jump: true },
    ]);
  });

  it('updateSettings splits the patch into UpdateSettings and the login item', async () => {
    await backend.updateSettings({ maxConcurrentRuns: 2, launchAtLogin: true });
    expect(sent('update_settings')).toEqual([{ input: { maxConcurrentRuns: 2 } }]);
    expect(sent('set_launch_at_login')).toEqual([{ enabled: true }]);
    await backend.updateSettings({ runLogRetentionDays: 30, serverConcurrency: { s1: 2 } });
    expect(sent('update_settings').at(-1)).toEqual({ input: { runLogRetentionDays: 30, serverConcurrency: { s1: 2 } } });
  });

  it('exposes what the real backend supports', () => {
    expect(backend.capabilities).toEqual({
      revealInFinder: true,
      testUnsavedAccess: false,
      notifications: true,
      serverConcurrencyOverrides: true,
      runLogRetention: true,
    });
  });
});

describe('events', () => {
  const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

  it('maps payloads and stops listening on unsubscribe', async () => {
    serve({}, { shouldMockEvents: true });
    const onState = vi.fn();
    const onProgress = vi.fn();
    const onInvalidated = vi.fn();
    const offState = backend.onRunState(onState);
    const offProgress = backend.onRunProgress(onProgress);
    const offInvalidated = backend.onReadModelInvalidated(onInvalidated);
    await tick();
    await emit('run://state', { ...r.events['run://state'], phase: null });
    await emit('run://progress', [
      { runId: 'r', planId: 'p', serverId: 's', phase: 'extracting', bytesDone: 1, bytesTotal: null, itemsDone: 0, itemsTotal: null, throughputBps: 0, etaS: null, currentItem: null },
    ]);
    await emit('readmodel://invalidated', r.events['readmodel://invalidated']);
    expect(onState).toHaveBeenCalledWith(expect.not.objectContaining({ phase: null }));
    expect(onState.mock.calls[0]?.[0]).toMatchObject({ state: 'succeeded' });
    expect(onProgress.mock.calls[0]?.[0]).toEqual([{ runId: 'r', planId: 'p', serverId: 's', phase: 'extracting', bytesDone: 1, itemsDone: 0, throughputBps: 0 }]);
    expect(onInvalidated).toHaveBeenCalledWith(r.events['readmodel://invalidated']);
    offState();
    offProgress();
    offInvalidated();
    await emit('run://state', r.events['run://state']);
    expect(onState).toHaveBeenCalledTimes(1);
  });

  it('an unsubscribe before listen() resolves still unlistens', async () => {
    serve({}, { shouldMockEvents: true });
    const onHealth = vi.fn();
    const off = backend.onServerHealth(onHealth);
    off();
    await tick();
    await emit('server://health', r.events['server://health']);
    expect(onHealth).not.toHaveBeenCalled();
    const onRepo = vi.fn();
    backend.onRepositoryStatus(onRepo);
    await tick();
    await emit('repository://status', r.events['repository://status']);
    expect(onRepo).toHaveBeenCalledWith(r.events['repository://status']);
  });
});
