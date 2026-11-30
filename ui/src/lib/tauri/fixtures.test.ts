/**
 * The mappers against REAL responses of the backend: `__fixtures__/responses.json`
 * is written by `ARKA_UPDATE_FIXTURES=1 cargo test -p arka-app --test ui_fixtures`
 * (headless backend, a Local server, a files task run twice). If the Rust DTOs
 * change, regenerate it and these tests say which mapper must follow.
 */
import { describe, expect, it } from 'vitest';
import { responses } from './__fixtures__/responses';
import {
  accessTestFromBackend,
  activityFromBackend,
  browseResultFromBackend,
  diagnosticsFromBackend,
  fileSelectionFromBackend,
  planDetailFromBackend,
  planFromBackend,
  readModelInvalidatedFromBackend,
  repositoryStatusFromBackend,
  retentionFromBackend,
  runDetailFromBackend,
  runOutcomeFromBackend,
  runStateFromBackend,
  schematicFromBackend,
  serverFromBackend,
  serverHealthFromBackend,
  settingsFromBackend,
  sourceFromBackend,
  scheduleFromBackend,
  optionsFromBackend,
  toBackendError,
  versionFromBackend,
  pageFromBackend,
} from './mappers';
import { errorCode } from '@/lib/errors';

/** No `null` may reach the screens (the contracts use absent fields). */
function expectNoNulls(value: unknown, path = '$'): void {
  expect(value, path).not.toBeNull();
  if (Array.isArray(value)) value.forEach((v, i) => expectNoNulls(v, `${path}[${i}]`));
  else if (value && typeof value === 'object') for (const [k, v] of Object.entries(value)) expectNoNulls(v, `${path}.${k}`);
}

const r = responses;

describe('real responses → UI contracts', () => {
  it('first use: an empty schematic', () => {
    const s = schematicFromBackend(r.getSchematicEmpty);
    expect(s.servers).toEqual([]);
    expect(s.resources).toEqual([]);
    expect(s.localNode.versionCount).toBe(0);
    expectNoNulls(s);
  });

  it('schematic, plan detail and plans', () => {
    const s = schematicFromBackend(r.getSchematic);
    expectNoNulls(s);
    expect(s.servers).toHaveLength(1);
    const resource = s.resources[0];
    expect(resource).toMatchObject({ kind: 'files', access: 'local', lineState: 'healthy', versionsKept: 2 });
    expect(resource?.lastRun?.outcome).toBe('succeeded');

    const detail = planDetailFromBackend(r.getPlanDetail);
    expectNoNulls(detail);
    expect(detail.versions).toHaveLength(2);
    expect(detail.versions.some((v) => v.pinned)).toBe(true);
    expect(detail.breakdown.length).toBeGreaterThan(0);

    const summary = r.listPlans[0];
    expect(summary).toBeDefined();
    if (!summary) return;
    const plan = planFromBackend(summary, r.getPlan, r.getSchematic.resources[0]);
    expectNoNulls(plan);
    expect(plan.source).toMatchObject({ kind: 'files', access: 'local', include: ['**/*'], exclude: ['**/*.tmp'], preserveMetadata: true });
    expect(plan.schedule).toEqual({ kind: 'cron', expression: '15 3 * * 1,3,5' });
    expect(plan.retention).toEqual({ keepLast: 7, minKeep: 1 });
    expect(plan.options).toEqual({ method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 });
    expect(plan.itemCount).toBe(4);
    expect(plan.versionsMax).toBe(7);
  });

  it('definitions survive a round trip through the UI shapes', () => {
    const d = r.getPlan;
    expect(retentionFromBackend(d.retention)).toEqual({ keepLast: 7, minKeep: 1 });
    expect(sourceFromBackend(d.source).kind).toBe('files');
    expect(scheduleFromBackend(d.schedule).kind).toBe('cron');
    expect(optionsFromBackend(d.options).method).toBe('deflate');
  });

  it('servers and the access test', () => {
    const server = serverFromBackend(r.getServer);
    expectNoNulls(server);
    expect(server).toMatchObject({ name: 'mac-local', host: 'localhost', accesses: ['local'], accessConfigs: [{ kind: 'local' }] });
    expect(server.planIds).toHaveLength(1);
    const test = accessTestFromBackend(r.testAccess);
    expect(test).toEqual({ ok: true, authenticated: true, latencyMs: 0 });
  });

  it('explorer and file selection', () => {
    const b = browseResultFromBackend(r.browseSource);
    expectNoNulls(b);
    expect(b.kind).toBe('directory');
    if (b.kind !== 'directory') return;
    expect(b.entries.filter((e) => e.isDir).map((e) => e.name)).toEqual(['cache', 'css', 'img']);
    const sel = fileSelectionFromBackend(r.previewFileSelection);
    expect(sel).toMatchObject({ files: 4, totalFiles: 5, truncated: false });
  });

  it('registry: versions, activity, outcomes and the run detail', () => {
    const versions = pageFromBackend(r.listVersions, versionFromBackend);
    expectNoNulls(versions);
    expect(versions.total).toBe(2);
    expect(versions.offset).toBe(0);
    expect(versions.items[0]?.runId).toBeTruthy();
    expect(versions.items.every((v) => v.status === 'available' && v.kind === 'files')).toBe(true);

    const activity = pageFromBackend(r.listActivity, activityFromBackend);
    expectNoNulls(activity);
    expect(activity.items.some((a) => a.category === 'run' && a.runId && a.versionId)).toBe(true);

    const outcomes = r.listRunOutcomes.map(runOutcomeFromBackend);
    expect(outcomes.map((o) => o.outcome)).toEqual(['succeeded', 'succeeded']);

    const run = runDetailFromBackend(r.getRunDetail, Date.now());
    expectNoNulls(run);
    expect(run.state).toBe('succeeded');
    expect(run.phases.map((p) => p.phase)).toEqual(expect.arrayContaining(['preparing', 'extracting', 'compressing', 'verifying', 'cataloging']));
    expect(run.phases.every((p) => p.outcome === 'succeeded')).toBe(true);
    expect(run.log.length).toBeGreaterThan(0);
    expect(run.versionId).toBeTruthy();
  });

  it('settings and diagnostics', () => {
    // `getSettings` brings the schedule; the pass in flight comes from `getVerificationStatus`.
    const verification = { ...r.getSettings.verification, lastPassAt: null, nextPassAt: null, running: false, checked: 0, total: 0 };
    const s = settingsFromBackend({ ...r.getSettings, verification }, false, r.getAppInfo);
    // `webhook: null` (none configured) and the pass dates are part of the operations contract.
    expect(s.notifications?.webhook).toBeNull();
    const { notifications, verification: shown, ...rest } = s;
    expectNoNulls(rest);
    expect(notifications?.runFailed).toBe(true);
    expect(shown?.everyDays).toBe(7);
    // The global thresholds of the space watch (10 % or 5 GB / 5 % or 1 GB).
    expect(s.space).toEqual({ lowPercent: 10, lowBytes: 5_000_000_000, criticalPercent: 5, criticalBytes: 1_000_000_000 });
    expect(s.stagingPath).toBe(r.getAppInfo.defaultStagingDir);
    expect(s.repositoryPath).toBe(r.getAppInfo.defaultRepositoryRoot);
    const d = diagnosticsFromBackend(r.getDiagnostics);
    expect(d.schedulerRunning).toBe(true);
    expect(d.databasePath.endsWith('arka.db')).toBe(true);
  });

  it('events', () => {
    const e = r.events;
    expectNoNulls(runStateFromBackend(e['run://state']));
    expectNoNulls(serverHealthFromBackend(e['server://health']));
    expect(repositoryStatusFromBackend(e['repository://status']).mounted).toBe(true);
    expect(readModelInvalidatedFromBackend(e['readmodel://invalidated']).keys[0]).toEqual(['schematic']);
  });

  it('errors the UI interprets', () => {
    expect(errorCode(toBackendError(r.errors.serverHasPlans))).toBe('server_has_plans');
    expect(errorCode(toBackendError(r.errors.notFound))).toBe('plan_not_found');
  });
});
