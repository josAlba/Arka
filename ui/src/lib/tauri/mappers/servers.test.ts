import { describe, expect, it } from 'vitest';
import type { AccessDetailDto, ServerDetailDto } from '@/bindings';
import type { AccessInputDto, ServerInputDto } from '@/lib/contracts';
import {
  appearanceToBackend,
  bytesToBase64,
  accessConfigFromBackend,
  accessInputToBackend,
  accessTestFailure,
  accessTestFromBackend,
  registerServerToBackend,
  serverEditToBackend,
  serverFromBackend,
  storedFingerprint,
  tlsFromBackend,
  tlsToBackend,
  serverGroupFromBackend,
} from './servers';

const FP = 'SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s';

describe('accesses', () => {
  it('maps stored accesses (no secrets) to the form configs', () => {
    expect(accessConfigFromBackend({ kind: 'local' })).toEqual({ kind: 'local' });
    expect(accessConfigFromBackend({ kind: 'mysql', port: 3307, user: 'backup', tls: 'disabled', authMethod: null, keyPath: null, hostKey: null })).toEqual({
      kind: 'mysql',
      port: 3307,
      user: 'backup',
      tls: 'disabled',
      hasSecret: true,
    });
    expect(accessConfigFromBackend({ kind: 'sftp', port: 22, user: 'deploy', authMethod: 'privateKey', keyPath: '~/.ssh/id_ed25519', hostKey: FP })).toEqual({
      kind: 'sftp',
      port: 22,
      user: 'deploy',
      auth: 'key',
      privateKeyPath: '~/.ssh/id_ed25519',
      hasSecret: false,
      hostKey: FP,
    });
    expect(accessConfigFromBackend({ kind: 'sftp', port: null, user: 'u', authMethod: 'password', hostKey: null })).toEqual({
      kind: 'sftp',
      port: 22,
      user: 'u',
      auth: 'password',
      hasSecret: true,
    });
    expect(accessConfigFromBackend({ kind: 'postgres', port: 5432, user: 'p', tls: 'required' })).toEqual({
      kind: 'postgres',
      port: 5432,
      user: 'p',
      tls: 'required',
      hasSecret: true,
    });
    expect(
      accessConfigFromBackend({
        kind: 'postgres',
        port: null,
        user: 'p',
        tls: 'disabled',
        tunnel: { sameServer: false, sftpCredentials: false, host: 'bastion', port: 2222, user: 'jump', authMethod: 'privateKey', keyPath: '~/.ssh/id', hostKey: FP, dbHost: 'db' },
      }),
    ).toEqual({
      kind: 'postgres',
      port: 5432,
      user: 'p',
      tls: 'disabled',
      hasSecret: true,
      tunnel: { via: 'bastion', credentials: 'own', host: 'bastion', port: 2222, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/id', hostKey: FP, dbHost: 'db' },
    });
    expect(accessConfigFromBackend({ kind: 'ftp', port: 990, user: 'web', ftpSecurity: 'implicit_tls', hostKey: FP })).toEqual({
      kind: 'ftp',
      port: 990,
      user: 'web',
      security: 'implicitTls',
      hasSecret: true,
      certificate: FP,
    });
    expect(accessConfigFromBackend({ kind: 'ftp', user: 'web', ftpSecurity: 'plain' })).toMatchObject({ port: 21, security: 'plain' });
    expect(accessConfigFromBackend({ kind: 'mysql' })).toMatchObject({ port: 3306, user: '', tls: 'preferred' });
  });

  it('maps TLS modes both ways (verify_identity survives an edit)', () => {
    expect(tlsFromBackend('verify_identity')).toBe('required');
    expect(tlsFromBackend(null)).toBe('preferred');
    expect(tlsToBackend('required', 'verify_identity')).toBe('verifyIdentity');
    expect(tlsToBackend('required', 'required')).toBe('required');
    expect(tlsToBackend('disabled', 'verify_identity')).toBe('disabled');
  });

  it('maps form accesses to AccessInput (an empty secret keeps the stored one)', () => {
    const cases: [AccessInputDto, ReturnType<typeof accessInputToBackend>][] = [
      [{ kind: 'local' }, { kind: 'local' }],
      [
        { kind: 'mysql', port: 3306, user: 'root', tls: 'preferred', password: 'pw' },
        { kind: 'mysql', port: 3306, user: 'root', password: 'pw', tls: 'preferred', tunnel: null },
      ],
      [
        { kind: 'mysql', port: 3306, user: 'root', tls: 'required' },
        { kind: 'mysql', port: 3306, user: 'root', password: null, tls: 'required', tunnel: null },
      ],
      [
        {
          kind: 'postgres',
          port: 5432,
          user: 'pg',
          tls: 'disabled',
          password: 'pw',
          tunnel: { via: 'bastion', host: 'bastion', credentials: 'own', port: 22, user: 'jump', auth: 'password', password: 'jp' },
        },
        {
          kind: 'postgres',
          port: 5432,
          user: 'pg',
          password: 'pw',
          tls: 'disabled',
          tunnel: { sameServer: false, host: 'bastion', dbHost: null, useSftpCredentials: false, port: 22, user: 'jump', auth: { method: 'password', password: 'jp' } },
        },
      ],
      [
        {
          kind: 'mysql',
          port: 3306,
          user: 'root',
          tls: 'preferred',
          tunnel: { via: 'bastion', host: 'bastion', credentials: 'own', port: 22, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/id' },
        },
        {
          kind: 'mysql',
          port: 3306,
          user: 'root',
          password: null,
          tls: 'preferred',
          tunnel: { sameServer: false, host: 'bastion', dbHost: null, useSftpCredentials: false, port: 22, user: 'jump', auth: { method: 'privateKey', keyPath: '~/.ssh/id', passphrase: null } },
        },
      ],
      [
        { kind: 'ftp', port: 21, user: 'web', security: 'plain', password: 'pw' },
        { kind: 'ftp', port: 21, user: 'web', password: 'pw', security: 'plain' },
      ],
      [
        { kind: 'sftp', port: 22, user: 'u', auth: 'password', password: 'pw' },
        { kind: 'sftp', port: 22, user: 'u', auth: { method: 'password', password: 'pw' } },
      ],
      [
        { kind: 'sftp', port: 2222, user: 'u', auth: 'key', privateKeyPath: '~/.ssh/id', passphrase: '' },
        { kind: 'sftp', port: 2222, user: 'u', auth: { method: 'privateKey', keyPath: '~/.ssh/id', passphrase: null } },
      ],
    ];
    for (const [ui, backend] of cases) expect(accessInputToBackend(ui)).toEqual(backend);
  });
});

const detail: ServerDetailDto = {
  summary: {
    id: 's1',
    name: 'web-01',
    host: '10.0.0.5',
    tags: ['prod'],
    health: 'online',
    latencyMs: 12,
    offlineSince: null,
    accesses: ['mysql', 'sftp'],
    planCount: 1,
    identity: { color: { kind: 'palette', color: 'identity-7' }, hue: 255, source: 'own', icon: null },
  },
  accesses: [
    { kind: 'mysql', port: 3306, user: 'root', tls: 'verify_identity' },
    { kind: 'sftp', port: 22, user: 'deploy', authMethod: 'password', hostKey: FP },
  ],
  plans: [{ id: 'p1' } as ServerDetailDto['plans'][number]],
};

describe('a borrowed login', () => {
  it('travels as loginFrom both ways', () => {
    const detail = { kind: 'mysql', port: 3306, user: 'deploy', tls: 'preferred', loginFrom: 'sftp' } as const;
    expect(accessConfigFromBackend(detail)).toMatchObject({ kind: 'mysql', loginFrom: 'sftp' });
    expect(accessInputToBackend({ kind: 'ftp', port: 21, user: 'deploy', security: 'explicitTls', loginFrom: 'sftp' })).toMatchObject({ loginFrom: 'sftp' });
  });
});

describe('servers', () => {
  it('maps GetServer to ServerDto', () => {
    expect(serverFromBackend(detail)).toEqual({
      id: 's1',
      name: 'web-01',
      host: '10.0.0.5',
      health: 'online',
      latencyMs: 12,
      accesses: ['mysql', 'sftp'],
      identity: { color: { kind: 'palette', color: 'identity-7' }, hue: 255, source: 'own' },
      accessConfigs: [
        { kind: 'mysql', port: 3306, user: 'root', tls: 'required', hasSecret: true },
        { kind: 'sftp', port: 22, user: 'deploy', auth: 'password', hasSecret: true, hostKey: FP },
      ],
      planIds: ['p1'],
    });
  });

  it('registers with trimmed names and no tags', () => {
    expect(registerServerToBackend({ name: ' web ', host: ' h ', accesses: [{ kind: 'local' }] })).toEqual({
      name: 'web',
      host: 'h',
      tags: [],
      accesses: [{ kind: 'local' }],
      groupId: null,
    });
    expect(registerServerToBackend({ name: 'web', host: 'h', accesses: [{ kind: 'local' }], groupId: 'g1' }).groupId).toBe('g1');
  });

  it('splits an edit into AddAccess, UpdateServer and RemoveAccess', () => {
    const input: ServerInputDto = {
      name: 'web-02',
      host: '10.0.0.6',
      accesses: [
        { kind: 'mysql', port: 3306, user: 'root', tls: 'required' },
        { kind: 'local' },
      ],
    };
    expect(serverEditToBackend(detail, input)).toEqual({
      add: [{ kind: 'local' }],
      update: {
        serverId: 's1',
        name: 'web-02',
        host: '10.0.0.6',
        tags: ['prod'],
        accesses: [{ kind: 'mysql', port: 3306, user: 'root', password: null, tls: 'verifyIdentity', tunnel: null }],
      },
      remove: ['sftp'],
    });
  });

  it('shows PostgreSQL and FTP accesses, so an edit can also remove them', () => {
    const withPostgres = { ...detail, accesses: [...detail.accesses, { kind: 'postgres' as const, port: 5432, user: 'pg' }] };
    const form = serverFromBackend(withPostgres);
    expect(form.accessConfigs.some((c) => c.kind === 'postgres')).toBe(true);
    const edit = serverEditToBackend(withPostgres, { name: 'web-02', host: '10.0.0.6', accesses: [{ kind: 'mysql', port: 3306, user: 'root', tls: 'required' }] });
    // SFTP last: an access may borrow its login (SDD §6.2).
    expect(edit.remove).toEqual(['postgres', 'sftp']);
  });

  it('finds the fingerprint an access already trusts', () => {
    expect(storedFingerprint({ kind: 'sftp', hostKey: FP })).toBe(FP);
    expect(storedFingerprint({ kind: 'ftp', hostKey: FP })).toBe(FP);
    expect(storedFingerprint({ kind: 'mysql', tunnel: { sameServer: false, sftpCredentials: false, host: 'b', port: 22, user: 'u', authMethod: 'password', hostKey: FP, dbHost: 'db' } })).toBe(FP);
    expect(storedFingerprint({ kind: 'postgres' })).toBeUndefined();
    expect(storedFingerprint(undefined)).toBeUndefined();
  });
});

describe('TestAccess', () => {
  it('maps a successful test', () => {
    expect(accessTestFromBackend({ kind: 'mysql', latencyMs: 4, serverVersion: '8.4.3', hostKey: null, hostKeyTrusted: false, authenticated: true })).toEqual({
      ok: true,
      authenticated: true,
      latencyMs: 4,
      serverVersion: '8.4.3',
    });
  });
  it('flags a new and a changed host key', () => {
    const t = { kind: 'sftp' as const, latencyMs: 9, serverVersion: 'OpenSSH_9.6', hostKey: FP, hostKeyTrusted: false, authenticated: true };
    expect(accessTestFromBackend(t).hostKey).toEqual({ subject: 'ssh', fingerprint: FP, trusted: false, changed: false });
    expect(accessTestFromBackend(t, 'SHA256:other').hostKey).toEqual({ subject: 'ssh', fingerprint: FP, trusted: false, changed: true });
    expect(accessTestFromBackend({ ...t, hostKeyTrusted: true }, FP).hostKey).toEqual({ subject: 'ssh', fingerprint: FP, trusted: true, changed: false });
    expect(accessTestFromBackend({ ...t, kind: 'postgres' }, null, true).hostKey?.subject).toBe('tunnel');
    // A database reached directly: its key is its TLS certificate.
    expect(accessTestFromBackend({ ...t, kind: 'postgres' }).hostKey?.subject).toBe('certificate');
    expect(accessTestFromBackend({ ...t, kind: 'ftp' }).hostKey?.subject).toBe('certificate');
  });
  it('a key never confirmed stops the test before logging in', () => {
    const r = accessTestFromBackend({ kind: 'sftp', latencyMs: 0, hostKey: FP, hostKeyTrusted: false, authenticated: false });
    expect(r.authenticated).toBe(false);
    expect(r.latencyMs).toBeUndefined();
    expect(r.hostKey?.trusted).toBe(false);
  });
  it('classifies connector failures for the hints', () => {
    const fail = (details: string) => accessTestFailure({ code: 'connector', messageKey: 'errors.connector', details });
    expect(fail('connector error AuthFailed: Access denied for user')).toEqual({ ok: false, error: { code: 'auth', message: 'Access denied for user' } });
    expect(fail('connector error Timeout: no answer in 10 s').error?.code).toBe('timeout');
    expect(fail('connector error Network: Connection refused (os error 61)').error?.code).toBe('refused');
    expect(fail('connector error Network: failed to lookup address information').error?.code).toBe('dns');
    expect(fail('connector error Tls: bad certificate').error?.code).toBe('tls');
    expect(fail('connector error Protocol: weird').error?.code).toBe('unknown');
    expect(fail('something else')).toEqual({ ok: false, error: { code: 'unknown', message: 'something else' } });
  });
});

describe('AccessDetailDto nulls', () => {
  it('never leaks null into the configs', () => {
    const a: AccessDetailDto = { kind: 'sftp', port: null, user: null, tls: null, authMethod: null, keyPath: null, hostKey: null };
    expect(JSON.stringify(accessConfigFromBackend(a))).not.toContain('null');
  });
});

describe('appearance', () => {
  it('sends absent colour and icon as null (inherit / default)', () => {
    expect(appearanceToBackend({})).toEqual({ color: null, icon: null });
    expect(appearanceToBackend({ color: { kind: 'custom', hue: 212 }, icon: { kind: 'image', id: 'img-1' } })).toEqual({
      color: { kind: 'custom', hue: 212 },
      icon: { kind: 'image', id: 'img-1' },
    });
  });

  it('encodes upload bytes as base64, also past the chunk size', () => {
    expect(bytesToBase64(Uint8Array.from([0x89, 0x50, 0x4e, 0x47]))).toBe('iVBORw==');
    const big = new Uint8Array(0x8000 * 2 + 3).fill(65);
    expect(atob(bytesToBase64(big))).toHaveLength(big.length);
  });

  it('a group keeps its identity without nulls', () => {
    const g = serverGroupFromBackend({
      id: 'g1',
      name: 'Producción',
      identity: { color: { kind: 'palette', color: 'identity-8' }, hue: 275, source: 'own', icon: null },
      position: 0,
      serverCount: 1,
      planCount: 1,
      enabledPlanCount: 1,
      copyingCount: 0,
      state: 'healthy',
      storedBytes: 10,
    });
    expect(g.identity).toEqual({ color: { kind: 'palette', color: 'identity-8' }, hue: 275, source: 'own' });
  });
});
