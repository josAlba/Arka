import { describe, expect, it } from 'vitest';
import { createMockBackend } from './index';

function mock() {
  return createMockBackend({ autoStart: false });
}

describe('mock G-alerts', () => {
  it('the story: a critical server, a low one, an unmeasurable one and this Mac', async () => {
    const m = mock();
    const o = await m.getSpaceOverview();
    const by = (name: string) => o.subjects.find((s) => s.name === name);
    expect(by('web-01')?.level).toBe('critical');
    expect(by('nas-media')?.level).toBe('low');
    expect(by('api-02')?.paths[0]?.unavailable?.code).toBe('databaseOnly');
    expect(by('legacy')?.paths[0]?.unavailable?.code).toBe('sftpNotReported');
    expect(o.subjects.some((s) => s.kind === 'thisMac')).toBe(true);
    await expect(m.checkSpaceNow({ kind: 'server', id: 'srv-crm-db' })).rejects.toThrow('server_offline');
    m.stop();
  });

  it('a watch that is off measures nothing and resolves its alerts', async () => {
    const m = mock();
    await m.setSpaceWatch({ kind: 'server', id: 'srv-web-01' }, false);
    const web = (await m.getSpaceOverview({ kind: 'server', id: 'srv-web-01' })).subjects[0];
    expect(web?.enabled).toBe(false);
    expect(web?.paths).toEqual([]);
    await expect(m.checkSpaceNow({ kind: 'server', id: 'srv-web-01' })).rejects.toThrow('invalid_input');
    const open = await m.listAlerts({ openOnly: true, kinds: ['lowSpace'], serverId: 'srv-web-01' }, { page: 0, pageSize: 20 });
    expect(open.total).toBe(0);
    m.stop();
  });

  it('a failed run opens, repeats and resolves its alert', async () => {
    const m = mock();
    const before = (await m.getAlertSummary()).unread;
    m.engine.runState.emit({ runId: 'r1', planId: 'plan-shop', serverId: 'srv-web-01', state: 'failed' });
    m.engine.runState.emit({ runId: 'r2', planId: 'plan-shop', serverId: 'srv-web-01', state: 'failed' });
    const page = await m.listAlerts({ kinds: ['runFailed'], planId: 'plan-shop' }, { page: 0, pageSize: 20 });
    expect(page.items[0]?.count).toBe(2);
    expect((await m.getAlertSummary()).unread).toBe(before + 1);
    m.engine.runState.emit({ runId: 'r3', planId: 'plan-shop', serverId: 'srv-web-01', state: 'succeeded' });
    expect((await m.listAlerts({ kinds: ['runFailed'], planId: 'plan-shop' }, { page: 0, pageSize: 20 })).items[0]?.state).toBe('resolved');
    m.stop();
  });

  it('read, resolve, search and clear', async () => {
    const m = mock();
    expect((await m.listAlerts({ search: 'CRM' }, { page: 0, pageSize: 50 })).total).toBeGreaterThan(0);
    const all = await m.listAlerts({}, { page: 0, pageSize: 50 });
    const open = all.items.find((a) => a.state === 'open');
    if (!open) throw new Error('no open alert');
    await m.resolveAlert(open.id);
    await m.markAlertsRead();
    expect((await m.getAlertSummary()).unread).toBe(0);
    const cleared = await m.clearResolvedAlerts();
    expect(cleared).toBeGreaterThan(0);
    expect((await m.listAlerts({}, { page: 0, pageSize: 50 })).items.every((a) => a.state === 'open')).toBe(true);
    m.stop();
  });

  it('a restore that does not fit is flagged in its preview', async () => {
    const m = mock();
    const plan = await m.getRestorePlan('srv-web-01');
    const files = plan.lanes.find((l) => l.kind === 'files');
    const version = files?.versions.find((v) => v.restorable)?.id ?? files?.versions[0]?.id;
    if (!version) throw new Error('no files version');
    const p = await m.previewRestore({
      items: [{ versionId: version, target: { kind: 'serverFiles', serverId: 'srv-web-01', access: 'sftp', root: '/var/www', conflict: 'skip', subset: [] } }],
      safetyBackup: false,
    });
    expect(p.items[0]?.spacePath).toBe('/var/www');
    expect(p.items[0]?.freeBytes).toBeGreaterThan(0);
    expect(p.items[0]?.insufficientSpace).toBe(true);
    m.stop();
  });
});
