import { describe, expect, it } from 'vitest';
import { emptyAccess } from './form';
import { formTransit } from './transit';

describe('wizard transit lock', () => {
  it('follows the domain: pinned, unverified or open', () => {
    const mysql = { ...emptyAccess('mysql') };
    expect(formTransit({ ...mysql, tls: 'disabled' })?.security).toBe('open');
    expect(formTransit({ ...mysql, tls: 'preferred' })).toEqual({ encrypted: false, security: 'open', channel: 'tlsIfOffered' });
    expect(formTransit({ ...mysql, tls: 'preferred', certificate: 'SHA256:x' })?.security).toBe('verified');
    expect(formTransit({ ...mysql, tls: 'required' })?.security).toBe('unverified');
    expect(formTransit({ ...mysql, tls: 'required', certificate: 'SHA256:x' })?.security).toBe('verified');
    expect(formTransit({ ...mysql, tunnel: { ...mysql.tunnel, mode: 'server' } })?.channel).toBe('sshTunnel');
    expect(formTransit({ ...emptyAccess('ftp'), ftpSecurity: 'plain' })?.security).toBe('open');
    expect(formTransit(emptyAccess('sftp'))?.security).toBe('verified');
    expect(formTransit(emptyAccess('local'))).toBeUndefined();
  });
});
