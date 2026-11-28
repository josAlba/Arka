import { describe, expect, it } from 'vitest';
import type { SchematicDto } from '@/lib/contracts';
import { buildGraph } from './graph';
import { aggregateTransit, transitKey } from './transit';
import { transitOf } from '@/lib/mock/transit';

describe('transit lock', () => {
  it('a line is open as soon as one of its resources travels in clear', () => {
    expect(aggregateTransit([])).toBeUndefined();
    expect(aggregateTransit([undefined, { encrypted: true, channel: 'ssh' }])).toEqual({ encrypted: true, channel: 'ssh' });
    expect(
      aggregateTransit([
        { encrypted: true, channel: 'tls' },
        { encrypted: false, channel: 'plainFtp' },
      ]),
    ).toEqual({ encrypted: false, channel: 'plainFtp' });
    expect(transitKey('sshTunnel')).toBe('schematic.transit.channel.sshTunnel');
  });

  it('the mock derives it from the access like the domain', () => {
    expect(transitOf({ kind: 'local' })).toBeUndefined();
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'disabled', hasSecret: true })).toEqual({ encrypted: false, channel: 'plainDatabase' });
    expect(transitOf({ kind: 'postgres', port: 5432, user: 'u', tls: 'disabled', hasSecret: true, tunnel: { via: 'bastion', credentials: 'own', host: 'b', port: 22, user: 'j', auth: 'key', dbHost: 'db' } })).toEqual({
      encrypted: true,
      channel: 'sshTunnel',
    });
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'preferred', hasSecret: true })?.encrypted).toBe(true);
    expect(transitOf({ kind: 'ftp', port: 21, user: 'u', security: 'plain', hasSecret: true })).toEqual({ encrypted: false, channel: 'plainFtp' });
    expect(transitOf({ kind: 'ftp', port: 990, user: 'u', security: 'implicitTls', hasSecret: true })?.channel).toBe('ftps');
  });

  it('every line of the graph carries the lock of its resources', () => {
    const identity = { hue: 200, source: 'own' as const };
    const resource = (id: string, transit?: { encrypted: boolean; channel: 'ssh' | 'plainFtp' }) => ({
      id,
      serverId: 's1',
      kind: 'files' as const,
      access: 'ftp' as const,
      title: `/${id}`,
      scheduleLabel: '',
      versionsKept: 0,
      storedBytes: 0,
      enabled: true,
      lineState: 'healthy' as const,
      identity,
      ...(transit ? { transit } : {}),
    });
    const dto: SchematicDto = {
      localNode: { hostName: 'mac', model: 'mac-mini', repositoryPath: '/r', mounted: true, totalBytes: 1, freeBytes: 1, usedByArkaBytes: 0, versionCount: 0, activeRuns: 0 },
      servers: [{ id: 's1', name: 'ftp-01', host: 'h', health: 'online', accesses: ['ftp'], identity }],
      resources: [resource('a', { encrypted: false, channel: 'plainFtp' }), resource('b')],
    };
    const lines = buildGraph(dto, { collapsed: {}, closing: {} }).edges.filter((e) => e.kind === 'line');
    const byPlan = Object.fromEntries(lines.map((e) => [e.data.planIds.join(','), e.kind === 'line' ? e.data.transit : undefined]));
    expect(byPlan.a).toEqual({ encrypted: false, channel: 'plainFtp' });
    expect(byPlan.b).toBeUndefined();
  });
});
