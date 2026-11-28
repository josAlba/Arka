import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ContainerLogChunk, ContainerLogsEndDto } from '../contracts-containers';
import { BackendError } from '../errors';
import { dbEngineOf, metricsHistory } from './container-actions';
import { createMockBackend } from './index';

function mock() {
  const m = createMockBackend({ autoStart: false, showcase: true, engine: { latencyMs: 0 } });
  m.containers.actionDelayMs = 0;
  m.containers.serverBusy = () => false;
  return m;
}

async function container(m: ReturnType<typeof mock>, name: string) {
  const c = (await m.getContainerMap()).containers.find((x) => x.name === name);
  if (!c) throw new Error(name);
  return c;
}

/** The `IpcError` a promise rejects with. */
async function failure(p: Promise<unknown>): Promise<{ code: string; messageKey?: string; details?: string }> {
  try {
    await p;
  } catch (e) {
    if (!(e instanceof BackendError)) throw e;
    return { code: e.code, ...(e.messageKey ? { messageKey: e.messageKey } : {}), ...(e.details ? { details: e.details } : {}) };
  }
  throw new Error('expected a failure');
}

afterEach(() => {
  vi.useRealTimers();
});

describe('mock containers · phase 3', () => {
  it('the detail tells the database engine, the backup tasks and whether actions are possible', async () => {
    const m = mock();
    const db = await container(m, 'shop-db');
    const detail = await m.getContainerDetail(db.serverId, db.id);
    expect(detail.dbEngine).toBe('mysql');
    expect(detail.actionsAvailable).toBe(true);
    expect(detail.backupPlans).toEqual([]);
    const web = await container(m, 'shop-web');
    expect((await m.getContainerDetail(web.serverId, web.id)).dbEngine).toBeUndefined();
    const nas = await container(m, 'jellyfin');
    expect((await m.getContainerDetail(nas.serverId, nas.id)).actionsAvailable).toBe(false);
    await m.setContainerMonitoringPaused(true);
    expect((await m.getContainerDetail(db.serverId, db.id)).actionsAvailable).toBe(false);
    m.stop();
  });

  it('an action needs the container name and monitoring on', async () => {
    const m = mock();
    const db = await container(m, 'shop-db');
    expect(await failure(m.runContainerAction(db.serverId, db.id, 'restart', 'shop'))).toEqual({
      code: 'validation',
      messageKey: 'errors.validation.containerActionNotConfirmed',
    });
    const off = await container(m, 'jellyfin');
    expect((await failure(m.runContainerAction(off.serverId, off.id, 'restart', 'jellyfin'))).code).toBe('container_monitoring_off');
    await m.setContainerMonitoringPaused(true);
    expect(await failure(m.runContainerAction(db.serverId, db.id, 'restart', 'shop-db'))).toEqual({
      code: 'container_monitoring_off',
      messageKey: 'errors.conflict.containerMonitoringOff',
    });
    m.stop();
  });

  it('stop, start and restart change the state, the restarts and the history', async () => {
    const m = mock();
    const db = await container(m, 'shop-db');
    expect(await m.runContainerAction(db.serverId, db.id, 'stop', 'shop-db')).toEqual({ outcome: 'done' });
    let now = await container(m, 'shop-db');
    expect(now.state).toBe('exited');
    expect(now.exitCode).toBe(0);
    expect(now.status).toBe('stopped');
    expect(await m.runContainerAction(db.serverId, db.id, 'stop', 'shop-db')).toEqual({ outcome: 'alreadyInState' });
    expect(await m.runContainerAction(db.serverId, db.id, 'start', 'shop-db')).toEqual({ outcome: 'done' });
    expect((await container(m, 'shop-db')).state).toBe('running');
    expect(await m.runContainerAction(db.serverId, db.id, 'start', 'shop-db')).toEqual({ outcome: 'alreadyInState' });
    const before = (await container(m, 'shop-db')).restarts;
    await m.runContainerAction(db.serverId, db.id, 'restart', 'shop-db');
    now = await container(m, 'shop-db');
    expect(now.restarts).toBe(before + 1);
    const history = (await m.getContainerDetail(db.serverId, db.id)).history.map((h) => h.message);
    expect(history.some((h) => h.includes('reiniciado desde Arka'))).toBe(true);
    expect(history.some((h) => h.includes('detenido desde Arka'))).toBe(true);
    // Audited in the activity log (category `containers`).
    const activity = await m.listActivity({}, { offset: 0, limit: 50 });
    expect(JSON.stringify(activity)).toContain('reiniciado desde Arka');
    m.stop();
  });

  it('an action waits for a running backup of the server', async () => {
    // Fake time that also follows real time: the mock answers through `setTimeout(0)`.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const m = mock();
    m.containers.serverBusy = (id) => id === 'srv-web-01';
    const db = await container(m, 'shop-db');
    let done = false;
    const p = m.runContainerAction(db.serverId, db.id, 'restart', 'shop-db').then(() => (done = true));
    await vi.advanceTimersByTimeAsync(1_500);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(2_000);
    await p;
    expect(done).toBe(true);
    m.stop();
  });

  it('logs: the tail, then a new line while following, until closed', async () => {
    // Fake time that also follows real time: the mock answers through `setTimeout(0)`.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const m = mock();
    const db = await container(m, 'shop-db');
    const chunks: ContainerLogChunk[] = [];
    const ends: ContainerLogsEndDto[] = [];
    const handle = await m.openContainerLogs(db.serverId, db.id, { tail: 100, follow: true, timestamps: true }, (c) => chunks.push(c), (e) => ends.push(e));
    await vi.advanceTimersByTimeAsync(100);
    const text = chunks.map((c) => c.text).join('');
    expect(text.split('\n').filter(Boolean)).toHaveLength(100);
    expect(chunks.some((c) => c.stream === 'stderr')).toBe(true);
    expect(text).toMatch(/^\d{4}-\d{2}-\d{2}T[\d:.]+Z /);
    const count = chunks.length;
    await vi.advanceTimersByTimeAsync(2_100);
    expect(chunks.length).toBe(count + 3);
    await handle.close();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(chunks.length).toBe(count + 3);
    expect(ends).toEqual([{ reason: 'closed' }]);
    m.stop();
  });

  it('logs without follow end as finished, and are deterministic', async () => {
    // Fake time that also follows real time: the mock answers through `setTimeout(0)`.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const m = mock();
    const web = await container(m, 'shop-web');
    const read = async () => {
      const out: string[] = [];
      const ends: string[] = [];
      await m.openContainerLogs(web.serverId, web.id, { tail: 20, follow: false, timestamps: false }, (c) => out.push(c.text), (e) => ends.push(e.reason));
      await vi.advanceTimersByTimeAsync(100);
      return { text: out.join(''), ends };
    };
    const a = await read();
    const b = await read();
    expect(a.ends).toEqual(['finished']);
    expect(a.text).toBe(b.text);
    expect(a.text).toContain('HTTP/1.1');
    m.stop();
  });

  it('metrics history: minutes for 24 h, hours for 7 and 30 days, with gaps', async () => {
    const m = mock();
    const day = await m.getContainerMetricsHistory('srv-web-01', 'shop-db', '24h');
    expect(day.resolution).toBe('minute');
    expect(day.points.length).toBeGreaterThan(300);
    expect(day.points.length).toBeLessThan(1440);
    const always = await m.getContainerMetricsHistory('srv-api-02', 'api-app', '24h');
    expect(always.points.length).toBe(1440 - 40);
    expect((await m.getContainerMetricsHistory('srv-api-02', 'api-app', '7d')).points.length).toBe(168 - 4);
    const month = await m.getContainerMetricsHistory('srv-api-02', 'api-app', '30d');
    expect(month.resolution).toBe('hour');
    expect(month.points.length).toBe(720 - 4);
    for (const p of month.points.slice(0, 50)) expect(p.cpuMax).toBeGreaterThanOrEqual(p.cpuAvg);
    // Oldest first.
    expect(Date.parse(month.points[0]?.at ?? '')).toBeLessThan(Date.parse(month.points.at(-1)?.at ?? ''));
    // Only running containers of monitored servers.
    expect((await m.getContainerMetricsHistory('srv-web-01', 'image-cleanup', '24h')).points).toEqual([]);
    expect((await m.getContainerMetricsHistory('srv-nas-media', 'jellyfin', '24h')).points).toEqual([]);
    m.stop();
  });

  it('the history is deterministic for a given instant', () => {
    const shape = { name: 'x', cpu: 10, memMiB: 100, netKBps: 5, monitoring: 'onDemand' as const };
    const now = Date.UTC(2026, 10, 27, 12);
    expect(metricsHistory(shape, '7d', now)).toEqual(metricsHistory(shape, '7d', now));
  });

  it('database containers: engine from the image, login tested, the task appears in backupPlans and Tasks', async () => {
    expect(dbEngineOf('mysql:8.4')).toBe('mysql');
    expect(dbEngineOf('mariadb:11')).toBe('mysql');
    expect(dbEngineOf('bitnami/postgresql:16')).toBe('postgres');
    expect(dbEngineOf('nginx:1.27')).toBeUndefined();
    const m = mock();
    const auth = await failure(m.listContainerDatabases('srv-web-01', 'shop-db', 'mysql', 'root', 'wrong'));
    expect(auth.code).toBe('connector');
    expect(auth.details).toContain('Access denied');
    expect(await failure(m.listContainerDatabases('srv-web-01', 'shop-web', 'mysql', 'root', 'x'))).toEqual({
      code: 'validation',
      messageKey: 'errors.validation.containerNotDatabase',
    });
    expect((await failure(m.listContainerDatabases('srv-web-01', 'shop-db', 'postgres', 'postgres', 'x'))).messageKey).toBe('errors.validation.containerNotDatabase');
    const dbs = await m.listContainerDatabases('srv-web-01', 'shop-db', 'mysql', 'root', 's3cret');
    expect(dbs.map((d) => d.name)).toEqual(['shop', 'shop_staging']);
    await m.setContainerDbCredentials('srv-web-01', 'shop-db', 'root', 's3cret');
    const planId = await m.createPlan({
      name: 'shop (shop-db)',
      serverId: 'srv-web-01',
      source: { kind: 'database', access: 'docker', database: 'shop', selection: { all: true, tables: [], structureOnly: [] }, container: { name: 'shop-db', engine: 'mysql', user: 'root' } },
      schedule: { kind: 'cron', expression: '0 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: true,
    });
    const db = await container(m, 'shop-db');
    expect((await m.getContainerDetail(db.serverId, db.id)).backupPlans).toEqual([{ planId, name: 'shop (shop-db)', database: 'shop' }]);
    const plan = (await m.listPlans()).find((p) => p.id === planId);
    expect(plan?.source).toMatchObject({ access: 'docker', container: { name: 'shop-db' } });
    m.stop();
  });
});
