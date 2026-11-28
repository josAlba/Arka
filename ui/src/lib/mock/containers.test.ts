import { describe, expect, it } from 'vitest';
import { createMockBackend } from './index';
import { statusOf } from './containers';

function mock() {
  return createMockBackend({ autoStart: false, showcase: true });
}

describe('mock containers', () => {
  it('the story: servers with Docker, statuses and no data where monitoring is off', async () => {
    const m = mock();
    const map = await m.getContainerMap();
    expect(map.servers.map((s) => s.name)).toEqual(expect.arrayContaining(['web-01', 'api-02', 'nas-media', 'legacy']));
    const nas = map.servers.find((s) => s.name === 'nas-media');
    expect(nas?.live).toBe(false);
    expect(map.containers.filter((c) => c.serverId === nas?.id).every((c) => c.status === 'noData')).toBe(true);
    expect(map.servers.find((s) => s.name === 'legacy')?.unreachableReason).toBe('socketPermission');
    expect(map.containers.find((c) => c.name === 'shop-api')?.status).toBe('degraded');
    // The Docker access is part of the servers (editor, chips, badge).
    expect((await m.listServers()).find((s) => s.name === 'web-01')?.accesses).toContain('docker');
    m.stop();
  });

  it('moving a container pins it and reports an earlier pattern', async () => {
    const m = mock();
    const db = (await m.getContainerMap()).containers.find((c) => c.name === 'shop-db');
    expect(db?.groupId).toBe('cgrp-tienda');
    // "Bases de datos" (*mysql*) is after "Tienda online": dragging shop-db there wins…
    await m.reorderContainerGroups(['cgrp-datos', 'cgrp-tienda', 'cgrp-observabilidad']);
    expect((await m.getContainerMap()).containers.find((c) => c.name === 'shop-db')?.groupId).toBe('cgrp-datos');
    const outcome = await m.moveContainerToGroup({ kind: 'container', serverId: 'srv-web-01', name: 'shop-db' }, 'cgrp-observabilidad');
    expect(outcome.shadowedBy?.groupName).toBe('Bases de datos');
    m.stop();
  });

  it('the preview of a rule and the pause', async () => {
    const m = mock();
    const preview = await m.previewGroupMembership(null, [{ kind: 'pattern', name: 'api-*' }, { kind: 'pattern', name: 'nothing-*' }]);
    expect(preview.entering.map((c) => c.name)).toEqual(expect.arrayContaining(['api-app', 'api-worker']));
    expect(preview.shadowed.map((c) => c.name)).toContain('api-redis');
    expect(preview.unmatchedSelectors).toEqual([1]);
    await m.setContainerMonitoringPaused(true);
    const map = await m.getContainerMap();
    expect(map.paused).toBe(true);
    expect(map.servers.every((s) => !s.live)).toBe(true);
    m.stop();
  });

  it('metrics only for watched, live servers', async () => {
    const m = mock();
    const seen: string[] = [];
    m.onContainerMetrics((e) => seen.push(e.serverId));
    await m.setContainerWatch(['srv-web-01', 'srv-nas-media']);
    m.containers.tick(Date.now() + 5_000);
    expect(seen).toEqual(['srv-web-01']);
    const history = await m.getContainerMetrics('srv-web-01');
    expect(history.length).toBeGreaterThan(0);
    m.stop();
  });

  it('the status table of SDD §14.8', () => {
    expect(statusOf({ state: 'exited', exitCode: 0, health: 'none', restartLoop: false })).toBe('stopped');
    expect(statusOf({ state: 'exited', exitCode: 1, health: 'none', restartLoop: false })).toBe('failed');
    expect(statusOf({ state: 'exited', exitCode: 0, oomKilled: true, health: 'none', restartLoop: false })).toBe('failed');
    expect(statusOf({ state: 'running', health: 'starting', restartLoop: false })).toBe('starting');
    expect(statusOf({ state: 'running', health: 'none', restartLoop: true })).toBe('degraded');
  });
});
