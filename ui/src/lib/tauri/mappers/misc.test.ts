/** Mappers of the explorer, runs, settings, events and errors. */
import { describe, expect, it } from 'vitest';
import type { DiagnosticsDto, PhaseDto, RunDetailDto } from '@/bindings';
import { BackendError, errorCode } from '@/lib/errors';
import { browseRequestToBackend, browseResultFromBackend, fileSelectionFromBackend, fileSelectionRequestToBackend } from './browse';
import { isIpcError, toBackendError, uiErrorCode } from './errors';
import { readModelInvalidatedFromBackend, repositoryStatusFromBackend, runProgressFromBackend, runStateFromBackend, serverHealthFromBackend } from './events';
import { phaseOutcomeFromBackend, runDetailFromBackend } from './runs';
import { diagnosticsFromBackend, settingsFromBackend, settingsPatchToBackend } from './settings';

describe('browse', () => {
  it('sends the database or the directory', () => {
    expect(browseRequestToBackend({ serverId: 's', access: 'mysql' })).toEqual({ serverId: 's', access: 'mysql', database: null, path: null });
    expect(browseRequestToBackend({ serverId: 's', access: 'mysql', path: 'shop' })).toEqual({ serverId: 's', access: 'mysql', database: 'shop', path: null });
    expect(browseRequestToBackend({ serverId: 's', access: 'sftp' })).toEqual({ serverId: 's', access: 'sftp', database: null, path: '/' });
    expect(browseRequestToBackend({ serverId: 's', access: 'local', path: '/Users' })).toMatchObject({ path: '/Users' });
  });
  it('maps databases, tables and directories (unknown sizes stay absent)', () => {
    expect(
      browseResultFromBackend({ kind: 'databases', engineVersion: '8.4.3', items: [{ name: 'shop', sizeBytes: 10, tableCount: 3 }, { name: 'x', sizeBytes: null, tableCount: null }] }),
    ).toEqual({ kind: 'databases', engineVersion: '8.4.3', databases: [{ name: 'shop', sizeBytes: 10, tableCount: 3 }, { name: 'x' }] });
    expect(browseResultFromBackend({ kind: 'databases', engineVersion: null, items: [] })).toEqual({ kind: 'databases', databases: [] });
    expect(
      browseResultFromBackend({ kind: 'tables', database: 'shop', items: [{ name: 'orders', kind: 'table', rows: 5, sizeBytes: 9 }, { name: 'v', kind: 'view', rows: null, sizeBytes: 0 }] }),
    ).toEqual({ kind: 'tables', database: 'shop', tables: [{ name: 'orders', rows: 5, sizeBytes: 9 }, { name: 'v', sizeBytes: 0 }] });
    expect(
      browseResultFromBackend({
        kind: 'directory',
        path: '/var/www',
        items: [
          { name: 'site', path: '/var/www/site', kind: 'directory', sizeBytes: 0, modifiedAt: '2026-11-01T00:00:00Z' },
          { name: 'a.txt', path: '/var/www/a.txt', kind: 'file', sizeBytes: 4, modifiedAt: null },
          { name: 'l', path: '/var/www/l', kind: 'symlink', sizeBytes: 0 },
        ],
      }),
    ).toEqual({
      kind: 'directory',
      path: '/var/www',
      entries: [
        { name: 'site', path: '/var/www/site', isDir: true, sizeBytes: 0, modifiedAt: '2026-11-01T00:00:00Z' },
        { name: 'a.txt', path: '/var/www/a.txt', isDir: false, sizeBytes: 4 },
        { name: 'l', path: '/var/www/l', isDir: false, sizeBytes: 0 },
      ],
    });
  });
  it('maps the file selection preview', () => {
    expect(fileSelectionRequestToBackend({ serverId: 's', access: 'local', root: '/r', include: ['**'], exclude: [] })).toEqual({
      serverId: 's',
      access: 'local',
      root: '/r',
      include: ['**'],
      exclude: [],
      followSymlinks: false,
      respectArkaignore: true,
      respectGitignore: false,
    });
    const p = {
      files: 1,
      bytes: 2,
      totalFiles: 3,
      totalBytes: 4,
      sample: ['a'],
      truncated: true,
      ignoreFiles: [{ path: '/r/.arkaignore', dir: '/r', rules: 2 }],
      ignoredFiles: 5,
      ignoredBytes: 6,
      ignoredDirs: 1,
      ignored: [{ path: 'cache', isDir: true, size: 0, file: '/r/.arkaignore', line: 1, pattern: 'cache/' }],
      ignoreWarnings: [{ file: '/r/.arkaignore', line: null, message: 'm' }],
    };
    expect(fileSelectionFromBackend(p)).toEqual({
      ...p,
      ignored: [{ path: 'cache', isDir: true, sizeBytes: 0, file: '/r/.arkaignore', line: 1, pattern: 'cache/' }],
      ignoreWarnings: [{ file: '/r/.arkaignore', message: 'm' }],
    });
  });
});

const phase = (over: Partial<PhaseDto>): PhaseDto => ({
  phase: 'extracting',
  attempt: 1,
  startedAt: '2026-11-26T03:00:01Z',
  finishedAt: '2026-11-26T03:00:03Z',
  bytes: 10,
  items: 2,
  outcome: 'completed',
  ...over,
});

const run: RunDetailDto = {
  runId: 'r',
  planId: 'p',
  planName: 'shop',
  serverId: 's',
  serverName: 'web',
  trigger: 'manual',
  state: 'succeeded',
  attempt: 1,
  maxRetries: 2,
  queuedAt: '2026-11-26T03:00:00Z',
  startedAt: '2026-11-26T03:00:00Z',
  finishedAt: '2026-11-26T03:00:05Z',
  durationMs: 5_000,
  versionId: 'v',
  error: null,
  phases: [phase({ phase: 'compressing', startedAt: '2026-11-26T03:00:03Z', finishedAt: '2026-11-26T03:00:04Z' }), phase({})],
  versionFile: 'web/db-shop/x.zip',
  logPath: '/logs/r.log',
  log: [{ ts: '2026-11-26T03:00:00Z', level: 'info', message: 'start' }],
};

describe('run detail', () => {
  it('maps phases (sorted), outcomes and the log', () => {
    const out = runDetailFromBackend(run, Date.parse('2026-11-26T04:00:00Z'));
    expect(out).toMatchObject({ runId: 'r', startedAt: '2026-11-26T03:00:00Z', endedAt: '2026-11-26T03:00:05Z', durationMs: 5_000, versionId: 'v' });
    expect(out.phases).toEqual([
      { phase: 'extracting', startedAt: '2026-11-26T03:00:01Z', durationMs: 2_000, outcome: 'succeeded', bytes: 10, items: 2 },
      { phase: 'compressing', startedAt: '2026-11-26T03:00:03Z', durationMs: 1_000, outcome: 'succeeded', bytes: 10, items: 2 },
    ]);
    expect(out).not.toHaveProperty('error');
    expect(out).not.toHaveProperty('kind');
    expect(out.log).toEqual(run.log);
  });
  it('measures live and queued runs up to now and shows the error message', () => {
    const now = Date.parse('2026-11-26T03:00:10Z');
    const live = runDetailFromBackend(
      { ...run, state: 'running', finishedAt: null, durationMs: null, phases: [phase({ finishedAt: null, outcome: null })] },
      now,
    );
    expect(live.durationMs).toBe(10_000);
    expect(live.phases[0]).toMatchObject({ durationMs: 9_000, outcome: 'running' });
    expect(live).not.toHaveProperty('endedAt');
    const queued = runDetailFromBackend({ ...run, state: 'queued', startedAt: null, finishedAt: null, durationMs: null, phases: [] }, now);
    expect(queued.startedAt).toBe(run.queuedAt);
    const failed = runDetailFromBackend({ ...run, state: 'failed', error: { kind: 'permanent', code: 'AuthFailed', message: 'denied' } }, now);
    expect(failed.error).toBe('denied');
  });
  it('closes phases a finished run left open', () => {
    expect(phaseOutcomeFromBackend(null, 'failed')).toBe('failed');
    expect(phaseOutcomeFromBackend(null, 'cancelled')).toBe('cancelled');
    expect(phaseOutcomeFromBackend('cancelled', 'running')).toBe('cancelled');
    expect(phaseOutcomeFromBackend('failed', 'retrying')).toBe('failed');
  });
});

describe('settings', () => {
  const app = { defaultStagingDir: '/Users/a/Library/Caches/Arka/staging' };
  it('maps settings, the login item and the default staging (unsupported fields stay absent)', () => {
    const s = settingsFromBackend(
      { repositoryRoot: '/Users/a/ArkaBackups', stagingDir: null, maxConcurrentRuns: 4, maxRunsPerServer: 1, defaultMinKeep: 1, repositoryMounted: true },
      true,
      app,
    );
    expect(s).toEqual({
      repositoryPath: '/Users/a/ArkaBackups',
      stagingPath: app.defaultStagingDir,
      maxConcurrentRuns: 4,
      perServerConcurrency: 1,
      serverConcurrency: {},
      launchAtLogin: true,
    });
    expect(settingsFromBackend({ repositoryRoot: '/r', stagingDir: '/tmp/st', maxConcurrentRuns: 2, maxRunsPerServer: 2, defaultMinKeep: 1, repositoryMounted: true }, false, app).stagingPath).toBe('/tmp/st');
  });
  it('splits a patch into UpdateSettings, the login item and the unsupported fields', () => {
    expect(settingsPatchToBackend({ maxConcurrentRuns: 3, perServerConcurrency: 2, repositoryPath: ' /r ' }, app)).toEqual({
      update: { maxConcurrentRuns: 3, maxRunsPerServer: 2, repositoryRoot: '/r' },
      launchAtLogin: undefined,
      unsupported: [],
    });
    expect(settingsPatchToBackend({ stagingPath: app.defaultStagingDir }, app).update).toEqual({ stagingDir: '' });
    expect(settingsPatchToBackend({ stagingPath: '/tmp/x' }, app).update).toEqual({ stagingDir: '/tmp/x' });
    expect(settingsPatchToBackend({ launchAtLogin: false }, app)).toEqual({ update: null, launchAtLogin: false, unsupported: [] });
    expect(settingsPatchToBackend({ runLogRetentionDays: 30, serverConcurrency: { s1: 3 } }, app)).toEqual({
      update: { runLogRetentionDays: 30, serverConcurrency: { s1: 3 } },
      launchAtLogin: undefined,
      unsupported: [],
    });
  });
  it('sends the notification switches and the schedule of the verification, never the webhook nor the status', () => {
    const notifications = { runFailed: true, restoreFailed: false, lowSpace: true, hostKeyChanged: true, verificationFailed: true, runSucceeded: false, webhook: 'https://h/…' };
    const verification = { enabled: true, everyDays: 3, windowStartHour: 2, windowEndHour: 5, lastPassAt: null, nextPassAt: null, running: false, checked: 0, total: 0 };
    expect(settingsPatchToBackend({ notifications, verification }, app).update).toEqual({
      notifications: { runFailed: true, restoreFailed: false, lowSpace: true, hostKeyChanged: true, verificationFailed: true, runSucceeded: false },
      verification: { enabled: true, everyDays: 3, windowStartHour: 2, windowEndHour: 5 },
    });
  });
  it('reads the operations settings of the backend', () => {
    const s = settingsFromBackend(
      {
        repositoryRoot: '/r',
        stagingDir: null,
        maxConcurrentRuns: 4,
        maxRunsPerServer: 1,
        defaultMinKeep: 1,
        repositoryMounted: true,
        serverConcurrency: { a: 2 },
        runLogRetentionDays: 30,
        notifications: { runFailed: true, restoreFailed: true, lowSpace: true, hostKeyChanged: true, verificationFailed: true, runSucceeded: false, webhook: null },
        verification: { enabled: true, everyDays: 7, windowStartHour: 1, windowEndHour: 6, lastPassAt: null, nextPassAt: null, running: false, checked: 0, total: 0 },
      },
      false,
      app,
    );
    expect(s.serverConcurrency).toEqual({ a: 2 });
    expect(s.runLogRetentionDays).toBe(30);
    expect(s.notifications?.webhook).toBeNull();
    expect(s.verification?.everyDays).toBe(7);
  });
  it('flattens the diagnostics', () => {
    const d: DiagnosticsDto = {
      app: {
        name: 'Arka',
        version: '0.1.0',
        identifier: 'com.arka.backup',
        build: 'debug',
        os: 'macos aarch64',
        dataDir: '/d',
        databasePath: '/d/arka.db',
        logsDir: '/l',
        defaultRepositoryRoot: '/r',
        defaultStagingDir: '/s',
        launchAtLogin: false,
      },
      runLogsDir: '/l/runs',
      schedulerRunning: true,
      repositoryMounted: true,
      keychainAvailable: false,
      pendingOutbox: 2,
      activeRuns: 1,
      uptimeS: 60,
    };
    expect(diagnosticsFromBackend(d)).toEqual({
      appVersion: '0.1.0',
      build: 'debug',
      os: 'macos aarch64',
      dataDir: '/d',
      databasePath: '/d/arka.db',
      logsDir: '/l',
      schedulerRunning: true,
      repositoryMounted: true,
      keychainAvailable: false,
      pendingOutbox: 2,
      activeRuns: 1,
      uptimeS: 60,
    });
  });
});

describe('events', () => {
  it('drops nulls from the payloads', () => {
    expect(
      runProgressFromBackend([
        { runId: 'r', planId: 'p', serverId: 's', phase: 'compressing', bytesDone: 1, bytesTotal: null, itemsDone: 0, itemsTotal: null, throughputBps: 5, etaS: null, currentItem: null },
      ]),
    ).toEqual([{ runId: 'r', planId: 'p', serverId: 's', phase: 'compressing', bytesDone: 1, itemsDone: 0, throughputBps: 5 }]);
    expect(runStateFromBackend({ runId: 'r', planId: 'p', serverId: 's', state: 'running', phase: null })).toEqual({ runId: 'r', planId: 'p', serverId: 's', state: 'running' });
    expect(serverHealthFromBackend({ serverId: 's', health: 'offline', latencyMs: null, offlineSince: '2026-11-26T00:00:00Z' })).toEqual({
      serverId: 's',
      health: 'offline',
      offlineSince: '2026-11-26T00:00:00Z',
    });
    expect(repositoryStatusFromBackend({ mounted: true, freeBytes: 1, usedByArkaBytes: 2 })).toEqual({ mounted: true, freeBytes: 1, usedByArkaBytes: 2 });
    expect(readModelInvalidatedFromBackend({ keys: [['schematic'], ['plan', 'p']] })).toEqual({ keys: [['schematic'], ['plan', 'p']] });
  });
});

describe('errors', () => {
  const ipc = (code: string, messageKey = `errors.${code}`, details = '') => ({ code, messageKey, details });
  it('keeps the codes the UI already knows', () => {
    for (const code of ['already_running', 'plan_disabled', 'server_offline', 'name_taken', 'runs_active', 'connector', 'unavailable']) {
      expect(uiErrorCode(ipc(code))).toBe(code);
    }
    expect(uiErrorCode(ipc('no_handler'))).toBe('internal');
  });
  it('maps validation errors by message key, then by details', () => {
    expect(uiErrorCode(ipc('validation', 'errors.validation.serverHasPlans', 'the server still has 1 backup plan(s)'))).toBe('server_has_plans');
    expect(uiErrorCode(ipc('validation', 'errors.validation.accessInUse'))).toBe('access_in_use');
    expect(uiErrorCode(ipc('validation', 'errors.validation.versionPinned'))).toBe('version_pinned');
    expect(uiErrorCode(ipc('validation', 'errors.validation.scheduleTooFrequent'))).toBe('invalid_schedule');
    expect(uiErrorCode(ipc('validation', 'errors.validation.invalidValue', 'invalid keep_last: must be ≥ 1'))).toBe('invalid_retention');
    expect(uiErrorCode(ipc('validation', 'errors.validation.invalidValue', 'invalid host: empty'))).toBe('invalid_input');
  });
  it('maps not_found by entity', () => {
    expect(uiErrorCode(ipc('not_found', 'errors.notFound', "plan '1' not found"))).toBe('plan_not_found');
    expect(uiErrorCode(ipc('not_found', 'errors.notFound', "server '1' not found"))).toBe('server_not_found');
    expect(uiErrorCode(ipc('not_found', 'errors.notFound', "version '1' not found"))).toBe('version_not_found');
    expect(uiErrorCode(ipc('not_found', 'errors.notFound', "secret 'x' not found"))).toBe('not_found');
  });
  it('turns any rejection into a BackendError the UI reads with errorCode', () => {
    expect(isIpcError(ipc('x'))).toBe(true);
    expect(isIpcError('x')).toBe(false);
    const e = toBackendError(ipc('validation', 'errors.validation.serverHasPlans', 'd'));
    expect(e).toBeInstanceOf(BackendError);
    expect(errorCode(e)).toBe('server_has_plans');
    expect((e as BackendError).details).toBe('d');
    expect(errorCode(toBackendError('boom'))).toBe('internal');
    expect(errorCode(toBackendError(new Error('x')))).toBe('internal');
    const same = new BackendError('unsupported');
    expect(toBackendError(same)).toBe(same);
  });
});
