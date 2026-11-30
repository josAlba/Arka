import { describe, expect, it } from 'vitest';
import type { SchematicDto, TransitDto } from '@/lib/contracts';
import { buildGraph } from './graph';
import { aggregateTransit, hintKey, securityKey, transitAttr, transitKey } from './transit';
import { transitOf } from '@/lib/mock/transit';

describe('transit lock', () => {
  it('a line shows the weakest lock of its resources', () => {
    const ssh = { encrypted: true, security: 'verified', channel: 'ssh' } as const;
    const tls = { encrypted: true, security: 'unverified', channel: 'tls' } as const;
    const ftp = { encrypted: false, security: 'open', channel: 'plainFtp' } as const;
    expect(aggregateTransit([])).toBeUndefined();
    expect(aggregateTransit([undefined, ssh])).toEqual(ssh);
    expect(aggregateTransit([ssh, tls])).toEqual(tls);
    expect(aggregateTransit([tls, ftp, ssh])).toEqual(ftp);
    expect(transitKey('sshTunnel')).toBe('schematic.transit.channel.sshTunnel');
  });

  it('the state and advice of each lock', () => {
    expect(securityKey({ encrypted: true, security: 'verified', channel: 'tls' })).toBe('schematic.transit.encrypted');
    expect(securityKey({ encrypted: true, security: 'unverified', channel: 'tls' })).toBe('schematic.transit.unverified');
    expect(securityKey({ encrypted: false, security: 'open', channel: 'tlsIfOffered' })).toBe('schematic.transit.mayBePlain');
    expect(securityKey({ encrypted: false, security: 'open', channel: 'plainFtp' })).toBe('schematic.transit.plain');
    expect(hintKey({ encrypted: true, security: 'verified', channel: 'ssh' })).toBeUndefined();
    expect(hintKey({ encrypted: true, security: 'unverified', channel: 'tls' })).toBe('schematic.transit.howToVerify');
    expect(hintKey({ encrypted: false, security: 'open', channel: 'plainDatabase' })).toBe('schematic.transit.howTo');
    expect(transitAttr({ encrypted: true, security: 'unverified', channel: 'tls' })).toBe('unverified');
  });

  it('the mock derives it from the access like the domain', () => {
    expect(transitOf({ kind: 'local' })).toBeUndefined();
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'disabled', hasSecret: true })).toEqual({ encrypted: false, security: 'open', channel: 'plainDatabase' });
    expect(transitOf({ kind: 'postgres', port: 5432, user: 'u', tls: 'disabled', hasSecret: true, tunnel: { via: 'bastion', credentials: 'own', host: 'b', port: 22, user: 'j', auth: 'key', dbHost: 'db' } })).toEqual({
      encrypted: true,
      security: 'verified',
      channel: 'sshTunnel',
    });
    // `preferred` may fall back to clear text until its certificate is pinned.
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'preferred', hasSecret: true })?.security).toBe('open');
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'preferred', hasSecret: true, certificate: 'SHA256:x' })?.security).toBe('verified');
    expect(transitOf({ kind: 'mysql', port: 3306, user: 'u', tls: 'required', hasSecret: true })?.security).toBe('unverified');
    expect(transitOf({ kind: 'ftp', port: 21, user: 'u', security: 'plain', hasSecret: true })).toEqual({ encrypted: false, security: 'open', channel: 'plainFtp' });
    expect(transitOf({ kind: 'ftp', port: 990, user: 'u', security: 'implicitTls', hasSecret: true })?.channel).toBe('ftps');
  });

  it('every line of the graph carries the lock of its resources', () => {
    const identity = { hue: 200, source: 'own' as const };
    const resource = (id: string, transit?: TransitDto) => ({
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
      resources: [resource('a', { encrypted: false, security: 'open', channel: 'plainFtp' }), resource('b')],
    };
    const lines = buildGraph(dto, { collapsed: {}, closing: {} }).edges.filter((e) => e.kind === 'line');
    const byPlan = Object.fromEntries(lines.map((e) => [e.data.planIds.join(','), e.kind === 'line' ? e.data.transit : undefined]));
    expect(byPlan.a).toEqual({ encrypted: false, security: 'open', channel: 'plainFtp' });
    expect(byPlan.b).toBeUndefined();
  });
});
