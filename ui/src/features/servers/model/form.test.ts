import { describe, expect, it } from 'vitest';
import type { AccessConfigDto, ServerDto } from '@/lib/contracts';
import { chunkFingerprint, shortFingerprint } from './fingerprint';
import { addableKinds, emptyAccess, emptyJump, emptyServerForm, formFromServer, ftpPortFor, isDatabase, loginLender, toAccessInput, toServerInput, withTrustedKey, withTunnelMode } from './form';
import { hasErrors, validateAccess, validateHost, validateServerForm } from './validation';

const existing = [
  { id: 'a', name: 'web-01' },
  { id: 'b', name: 'nas-media' },
];

function filled() {
  return {
    name: 'db-02',
    host: 'db-02.lan',
    accesses: [{ ...emptyAccess('mysql'), user: 'backup', password: 's3cret' }],
  };
}

describe('validateServerForm', () => {
  it('accepts a complete form', () => {
    expect(hasErrors(validateServerForm(filled(), existing, 'create'))).toBe(false);
  });

  it('requires name, host and at least one access', () => {
    const e = validateServerForm(emptyServerForm(), existing, 'create');
    expect(e.name).toBe('required');
    expect(e.host).toBe('required');
    expect(e.accesses).toBe('required');
  });

  it('rejects a duplicated name (case-insensitive) except itself', () => {
    expect(validateServerForm({ ...filled(), name: 'WEB-01' }, existing, 'create').name).toBe('taken');
    expect(validateServerForm({ ...filled(), name: 'web-01' }, existing, 'edit', 'a').name).toBeUndefined();
  });

  it('checks ports, users, key paths and passwords', () => {
    const form = {
      ...filled(),
      accesses: [
        { ...emptyAccess('mysql'), port: 70_000, user: '' },
        { ...emptyAccess('sftp'), user: 'deploy', privateKeyPath: ' ' },
      ],
    };
    const e = validateServerForm(form, existing, 'create');
    expect(e.access.mysql).toEqual({ port: 'range', user: 'required', password: 'required' });
    expect(e.access.sftp).toEqual({ keyPath: 'required' });
  });

  it('an access with a stored secret does not need it again when editing', () => {
    const form = { ...filled(), accesses: [{ ...emptyAccess('mysql'), user: 'backup', hasSecret: true }] };
    expect(validateServerForm(form, existing, 'edit', 'x').access.mysql).toBeUndefined();
    expect(validateServerForm(form, existing, 'create').access.mysql).toEqual({ password: 'required' });
  });

  it('local accesses have no fields to validate', () => {
    expect(hasErrors(validateServerForm({ name: 'mac', host: 'localhost', accesses: [emptyAccess('local')] }, existing, 'create'))).toBe(false);
  });

  it('with only local accesses the host is optional and saved as localhost', () => {
    const local = { name: 'mac', host: '', accesses: [emptyAccess('local')] };
    expect(validateServerForm(local, existing, 'create').host).toBeUndefined();
    expect(toServerInput(local).host).toBe('localhost');
    const dockerHere = { ...emptyAccess('docker'), docker: { ...emptyAccess('docker').docker, via: 'local' as const } };
    expect(validateServerForm({ ...local, accesses: [emptyAccess('local'), dockerHere] }, existing, 'create').host).toBeUndefined();
    // A network access makes it required again.
    const sftp = { ...local, accesses: [emptyAccess('local'), { ...emptyAccess('sftp'), user: 'u' }] };
    expect(validateServerForm(sftp, existing, 'create').host).toBe('required');
    expect(toServerInput(sftp).host).toBe('');
  });

  it('the local folder is optional, absolute and keeps its volume', () => {
    const volume = { uuid: 'ABCD-1234', relativeRoot: 'Fotos', label: 'FOTOS' };
    const a = { ...emptyAccess('local'), folder: ' /Volumes/FOTOS/Fotos ', folderVolume: volume };
    expect(toAccessInput(a)).toEqual({ kind: 'local', folder: { path: '/Volumes/FOTOS/Fotos', volume } });
    expect(toAccessInput(emptyAccess('local'))).toEqual({ kind: 'local' });
    expect(validateAccess({ ...a, folder: 'Fotos' }, 'create')).toEqual({ folder: 'invalid' });
    expect(validateAccess({ ...a, folder: 'C:\\Users\\ana' }, 'create')).toEqual({});
    const server = formFromServer({
      id: 's',
      name: 'mac',
      host: 'localhost',
      health: 'online',
      accesses: ['local'],
      identity: { hue: 163, source: 'accent' },
      planIds: [],
      accessConfigs: [{ kind: 'local', folder: { path: '/Users/ana', volume } }],
    });
    expect(server.accesses[0]).toMatchObject({ folder: '/Users/ana', folderVolume: volume });
  });

  it('validates hosts', () => {
    expect(validateHost('10.0.0.12')).toBeNull();
    expect(validateHost('web01.example.com')).toBeNull();
    expect(validateHost('[fe80::1]')).toBeNull();
    expect(validateHost('web 01')).toBe('invalid');
    expect(validateHost('  ')).toBe('required');
  });
});

describe('form → DTO', () => {
  it('omits empty secrets so the keychain entry is kept', () => {
    expect(toAccessInput({ ...emptyAccess('mysql'), user: ' backup ', hasSecret: true })).toEqual({
      kind: 'mysql',
      port: 3306,
      user: 'backup',
      tls: 'preferred',
    });
    expect(toAccessInput({ ...emptyAccess('mysql'), user: 'b', password: 'x' })).toMatchObject({ password: 'x' });
  });

  it('builds the SFTP variant for each auth method', () => {
    expect(toAccessInput({ ...emptyAccess('sftp'), user: 'deploy', auth: 'password', password: 'p' })).toEqual({
      kind: 'sftp',
      port: 22,
      user: 'deploy',
      auth: 'password',
      password: 'p',
    });
    expect(toAccessInput({ ...emptyAccess('sftp'), user: 'deploy', privateKeyPath: ' ~/.ssh/k ' })).toEqual({
      kind: 'sftp',
      port: 22,
      user: 'deploy',
      auth: 'key',
      privateKeyPath: '~/.ssh/k',
    });
    expect(toAccessInput(emptyAccess('local'))).toEqual({ kind: 'local' });
  });

  it('round-trips the SFTP bastion and each fingerprint separately', () => {
    const config: AccessConfigDto = {
      kind: 'sftp',
      port: 22,
      user: 'deploy',
      auth: 'key',
      privateKeyPath: '~/.ssh/id',
      hasSecret: false,
      hostKey: 'SHA256:target',
      jump: { host: 'bastion.example.com', port: 2222, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/jump', hostKey: 'SHA256:bastion' },
    };
    const form = formFromServer({ id: 's', name: 'web', host: 'web.lan', health: 'online', accesses: ['sftp'], identity: { hue: 1, source: 'accent' }, planIds: [], accessConfigs: [config] });
    const sftp = form.accesses[0]!;
    expect(sftp.jump).toMatchObject({ enabled: true, host: 'bastion.example.com', port: 2222, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/jump', hostKey: 'SHA256:bastion' });
    // The bastion's key is stored on the jump, never on the target.
    expect(withTrustedKey(sftp, 'SHA256:new-bastion', 'bastion')).toMatchObject({ jump: { hostKey: 'SHA256:new-bastion' } });
    expect(withTrustedKey(sftp, 'SHA256:new-target', 'ssh')).toMatchObject({ hostKey: 'SHA256:new-target' });
    expect(toAccessInput(sftp)).toMatchObject({
      kind: 'sftp',
      jump: { host: 'bastion.example.com', port: 2222, user: 'jump', auth: 'key', privateKeyPath: '~/.ssh/jump' },
    });
    // Turning it off sends no jump at all.
    expect(toAccessInput({ ...sftp, jump: emptyJump() })).not.toHaveProperty('jump');
    // A bastion has its own login: it can never be empty or borrow the SFTP one.
    expect(validateAccess({ ...sftp, jump: { ...sftp.jump, host: '', user: '' } }, 'create')).toMatchObject({ jumpHost: 'required', jumpUser: 'required' });
  });

  it('round-trips a stored server without secrets and trims the identity', () => {
    const server: ServerDto = {
      id: 's',
      name: 'web-01',
      host: '10.0.0.12',
      health: 'online',
      accesses: ['mysql', 'sftp'],
      identity: { hue: 163, source: 'accent' },
      planIds: [],
      accessConfigs: [
        { kind: 'mysql', port: 3306, user: 'backup', tls: 'required', hasSecret: true },
        { kind: 'sftp', port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id', hasSecret: false, hostKey: 'SHA256:abc' },
      ],
    };
    const form = formFromServer(server);
    expect(form.accesses[1]?.hostKey).toBe('SHA256:abc');
    expect(toServerInput({ ...form, name: ' web-01 ' })).toEqual({
      name: 'web-01',
      host: '10.0.0.12',
      accesses: [
        { kind: 'mysql', port: 3306, user: 'backup', tls: 'required' },
        { kind: 'sftp', port: 22, user: 'deploy', auth: 'key', privateKeyPath: '~/.ssh/id' },
      ],
      groupId: null,
    });
    expect(addableKinds(form)).toEqual(['postgres', 'ftp', 'local', 'docker', 'mongo', 'redis']);
    // The group travels with the form (a change moves the server).
    expect(toServerInput(formFromServer({ ...server, groupId: 'g1' })).groupId).toBe('g1');
  });
});

describe('PostgreSQL, FTP and SSH tunnels', () => {
  const tunnelled: ServerDto = {
    id: 's',
    name: 'db-interna',
    host: 'db.internal',
    health: 'online',
    accesses: ['postgres', 'ftp'],
    identity: { hue: 163, source: 'accent' },
    planIds: [],
    accessConfigs: [
      {
        kind: 'postgres',
        port: 5432,
        user: 'backup',
        tls: 'disabled',
        hasSecret: true,
        tunnel: {
          via: 'bastion',
          credentials: 'own',
          host: 'bastion.example.com',
          port: 2222,
          user: 'jump',
          auth: 'password',
          hostKey: 'SHA256:bastion',
          dbHost: 'db.internal',
        },
      },
      { kind: 'ftp', port: 990, user: 'web', security: 'implicitTls', hasSecret: true, certificate: 'SHA256:cert' },
    ],
  };

  it('round-trips a tunnel (the stored secrets are kept) and an FTPS access', () => {
    const form = formFromServer(tunnelled);
    const [pg, ftp] = form.accesses;
    expect(pg?.tunnel).toMatchObject({ mode: 'bastion', host: 'bastion.example.com', port: 2222, auth: 'password', hasSecret: true, hostKey: 'SHA256:bastion' });
    expect(ftp).toMatchObject({ ftpSecurity: 'implicitTls', hostKey: 'SHA256:cert' });
    expect(toServerInput(form).accesses).toEqual([
      {
        kind: 'postgres',
        port: 5432,
        user: 'backup',
        tls: 'disabled',
        tunnel: { via: 'bastion', host: 'bastion.example.com', dbHost: 'db.internal', credentials: 'own', port: 2222, user: 'jump', auth: 'password' },
      },
      { kind: 'ftp', port: 990, user: 'web', security: 'implicitTls' },
    ]);
    expect(validateServerForm(form, [], 'edit').access).toEqual({});
  });

  it('a disabled tunnel is not sent and a new one needs its fields', () => {
    const pg = { ...emptyAccess('postgres'), user: 'u', password: 'pw' };
    expect(toAccessInput(pg)).toEqual({ kind: 'postgres', port: 5432, user: 'u', tls: 'preferred', password: 'pw' });
    const on = { ...pg, tunnel: { ...pg.tunnel, mode: 'bastion' as const, useSftp: false, auth: 'password' as const } };
    expect(validateAccess(on, 'create')).toEqual({ tunnelHost: 'required', tunnelUser: 'required', tunnelPassword: 'required' });
    const bad = { ...on, tunnel: { ...on.tunnel, host: 'no válido', user: 'jump', password: 'x', port: 0 } };
    expect(validateAccess(bad, 'create')).toEqual({ tunnelHost: 'invalid', tunnelPort: 'range' });
    const key = { ...on, tunnel: { ...on.tunnel, host: 'bastion', user: 'jump', auth: 'key' as const, privateKeyPath: '' } };
    expect(validateAccess(key, 'create')).toEqual({ tunnelKeyPath: 'required' });
  });

  it('a tunnel through the server itself borrows the SFTP login by default', () => {
    const pg = { ...emptyAccess('postgres'), user: 'u', password: 'pw' };
    // Turning it on: through the server itself, with the SFTP login when there is one.
    const withSftp = withTunnelMode(pg.tunnel, 'server', true);
    expect(withSftp).toMatchObject({ mode: 'server', useSftp: true });
    expect(withTunnelMode(pg.tunnel, 'server', false)).toMatchObject({ mode: 'server', useSftp: false, port: 22, privateKeyPath: '~/.ssh/id_ed25519' });
    // A bastion never borrows it.
    expect(withTunnelMode(withSftp, 'bastion', true).useSftp).toBe(false);
    const on = { ...pg, tunnel: withSftp };
    expect(validateAccess(on, 'create')).toEqual({});
    expect(toAccessInput(on)).toEqual({ kind: 'postgres', port: 5432, user: 'u', tls: 'preferred', password: 'pw', tunnel: { via: 'server', credentials: 'sftp' } });
    // …which needs the SFTP access.
    const form = { name: 'db', host: 'db.local', accesses: [on] };
    expect(validateServerForm(form, [], 'create').access.postgres).toEqual({ tunnelSftp: 'missing' });
    expect(validateServerForm({ ...form, accesses: [on, { ...emptyAccess('sftp'), user: 'deploy' }] }, [], 'create').access.postgres).toBeUndefined();
    // Its own database host (the default, 127.0.0.1, is not sent).
    const custom = { ...on, tunnel: { ...on.tunnel, dbHost: '10.0.0.5' } };
    expect(toAccessInput(custom)).toMatchObject({ tunnel: { via: 'server', dbHost: '10.0.0.5', credentials: 'sftp' } });
    expect(validateAccess({ ...on, tunnel: { ...on.tunnel, dbHost: 'no válido' } }, 'create')).toEqual({ tunnelDbHost: 'invalid' });
  });

  it('FTP needs a password and follows the implicit TLS port', () => {
    const ftp = { ...emptyAccess('ftp'), user: 'web' };
    expect(validateAccess(ftp, 'create')).toEqual({ password: 'required' });
    expect(ftpPortFor('implicitTls', 21)).toBe(990);
    expect(ftpPortFor('explicitTls', 990)).toBe(21);
    expect(ftpPortFor('implicitTls', 2121)).toBe(2121);
  });

  it('a trusted key goes to the tunnel of a database, else to the access', () => {
    const pg = formFromServer(tunnelled).accesses[0];
    const ftp = formFromServer(tunnelled).accesses[1];
    if (!pg || !ftp) throw new Error('accesses');
    expect(withTrustedKey(pg, 'SHA256:new').tunnel?.hostKey).toBe('SHA256:new');
    expect(withTrustedKey(pg, 'SHA256:new', 'tunnel').tunnel?.hostKey).toBe('SHA256:new');
    expect(withTrustedKey(ftp, 'SHA256:new')).toEqual({ hostKey: 'SHA256:new' });
    // A database reached directly pins its TLS certificate, never the tunnel's key.
    const direct = { ...emptyAccess('mysql'), tls: 'required' as const };
    expect(withTrustedKey(direct, 'SHA256:tls', 'certificate')).toEqual({ certificate: 'SHA256:tls' });
    expect(withTrustedKey(direct, 'SHA256:tls')).toEqual({ certificate: 'SHA256:tls' });
    expect(withTrustedKey(pg, 'SHA256:tls', 'certificate')).toEqual({ certificate: 'SHA256:tls' });
    expect(isDatabase('postgres') && isDatabase('mysql') && !isDatabase('ftp')).toBe(true);
  });
});

describe('fingerprints', () => {
  it('splits the hash and groups the body', () => {
    expect(chunkFingerprint('SHA256:abcdefghij')).toEqual({ hash: 'SHA256', groups: ['abcd', 'efgh', 'ij'] });
    expect(shortFingerprint('SHA256:abcdefghijkl')).toBe('SHA256:abcd…ijkl');
    expect(chunkFingerprint('abcd1234').hash).toBe('');
  });
});

describe('a login borrowed from another access (SDD §6.2)', () => {
  const sftp = { ...emptyAccess('sftp'), user: 'deploy', auth: 'password' as const, password: 'pw' };
  const mysql = { ...emptyAccess('mysql'), loginFrom: 'sftp' as const };

  it('SFTP with a password lends its login, then FTP; never to itself', () => {
    const ftp = { ...emptyAccess('ftp'), user: 'web', password: 'x' };
    expect(loginLender({ accesses: [sftp, ftp] }, 'mysql')?.kind).toBe('sftp');
    expect(loginLender({ accesses: [{ ...sftp, auth: 'key' as const }, ftp] }, 'mysql')?.kind).toBe('ftp');
    expect(loginLender({ accesses: [ftp] }, 'ftp')).toBeNull();
    expect(loginLender({ accesses: [sftp] }, 'docker')).toBeNull();
  });

  it('sends the reference with the lender user and no password, and needs no fields of its own', () => {
    const form = { name: 'web', host: 'web.lan', accesses: [sftp, mysql] };
    expect(hasErrors(validateServerForm(form, existing, 'create'))).toBe(false);
    expect(toServerInput(form).accesses[1]).toEqual({ kind: 'mysql', port: 3306, user: 'deploy', tls: 'preferred', loginFrom: 'sftp' });
  });

  it('without the lender (or with a key) the access says why', () => {
    expect(validateServerForm({ name: 'web', host: 'web.lan', accesses: [mysql] }, existing, 'create').access.mysql).toEqual({ loginFrom: 'missing' });
    const key = { ...sftp, auth: 'key' as const, privateKeyPath: '~/.ssh/id' };
    expect(validateServerForm({ name: 'web', host: 'web.lan', accesses: [key, mysql] }, existing, 'create').access.mysql).toEqual({ loginFrom: 'missing' });
  });

  it('a stored borrowed login has no password of its own', () => {
    const form = formFromServer({
      id: 's',
      name: 'web',
      host: 'web.lan',
      health: 'online',
      accesses: ['sftp', 'ftp'],
      identity: { hue: 163, source: 'accent' },
      planIds: [],
      accessConfigs: [
        { kind: 'sftp', port: 22, user: 'deploy', auth: 'password', hasSecret: true },
        { kind: 'ftp', port: 21, user: 'deploy', security: 'explicitTls', hasSecret: true, loginFrom: 'sftp' },
      ],
    });
    expect(form.accesses[1]).toMatchObject({ loginFrom: 'sftp', hasSecret: false });
  });
});
