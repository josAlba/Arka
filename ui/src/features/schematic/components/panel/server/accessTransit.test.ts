import { describe, expect, it } from 'vitest';
import { accessEndpoint, accessTransit, sortAccesses } from './accessTransit';
import { SERVER_PANEL_ACTIONS, SERVER_PANEL_SECTIONS, bySlotOrder } from './slots';

describe('server panel', () => {
  it('locks of each access, as the domain decides them', () => {
    expect(accessTransit({ kind: 'sftp', port: 22, user: 'deploy', auth: 'password', hasSecret: true })).toEqual({ encrypted: true, security: 'verified', channel: 'ssh' });
    expect(accessTransit({ kind: 'ftp', port: 21, user: 'a', security: 'plain', hasSecret: true })).toEqual({ encrypted: false, security: 'open', channel: 'plainFtp' });
    expect(accessTransit({ kind: 'ftp', port: 21, user: 'a', security: 'explicitTls', hasSecret: true })?.channel).toBe('ftps');
    expect(accessTransit({ kind: 'mysql', port: 3306, user: 'b', tls: 'disabled', hasSecret: true })).toEqual({ encrypted: false, security: 'open', channel: 'plainDatabase' });
    expect(accessTransit({ kind: 'postgres', port: 5432, user: 'b', tls: 'preferred', hasSecret: true })?.channel).toBe('tlsIfOffered');
    expect(accessTransit({ kind: 'mysql', port: 3306, user: 'b', tls: 'required', hasSecret: true })?.security).toBe('unverified');
    expect(accessTransit({ kind: 'mysql', port: 3306, user: 'b', tls: 'preferred', hasSecret: true, certificate: 'SHA256:x' })?.security).toBe('verified');
    expect(accessTransit({ kind: 'local' })).toBeUndefined();
    expect(accessEndpoint({ kind: 'sftp', port: 22, user: 'deploy', auth: 'password', hasSecret: true })).toBe('deploy · :22');
    expect(sortAccesses([{ kind: 'mysql' as const }, { kind: 'local' as const }, { kind: 'sftp' as const }]).map((a) => a.kind)).toEqual(['sftp', 'local', 'mysql']);
  });

  it('slots are ordered and the built-in actions are there', () => {
    const ids = [...SERVER_PANEL_ACTIONS].sort(bySlotOrder).map((s) => s.id);
    expect(ids[0]).toBe('files');
    expect(ids).toContain('restore');
    expect(new Set(ids).size).toBe(ids.length);
    expect(new Set(SERVER_PANEL_SECTIONS.map((s) => s.id)).size).toBe(SERVER_PANEL_SECTIONS.length);
  });
});
