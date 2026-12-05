import { describe, expect, it } from 'vitest';
import { emptyAccess, toServerInput, type AccessForm } from '../../model/form';
import {
  accessSteps,
  afterSave,
  choiceState,
  derivesSftp,
  editAccess,
  effective,
  emptyDraft,
  firstInvalidStep,
  formOf,
  setTunnelMode,
  startAccess,
  stepIssues,
  stepsOf,
  touchedBy,
  validate,
  type WizardDraft,
} from './flow';

const server = (host = 'web-01.lan'): WizardDraft => ({ ...emptyDraft(), server: { name: 'web-01', host, groupId: null } });
const sftp = (patch: Partial<AccessForm> = {}): AccessForm => ({ ...emptyAccess('sftp'), user: 'deploy', ...patch });
const withSftp = (patch: Partial<AccessForm> = {}): WizardDraft => ({ ...server(), saved: [sftp(patch)] });
const current = (d: WizardDraft): AccessForm => {
  if (!d.current) throw new Error('no current access');
  return d.current;
};

describe('server wizard · steps', () => {
  it('a server step, the choice, the steps of the access and the end', () => {
    expect(stepsOf(server())).toEqual(['server', 'kind', 'done']);
    expect(stepsOf(startAccess(server(), 'sftp'))).toEqual(['server', 'kind', 'connection', 'jump', 'test', 'done']);
    expect(stepsOf(startAccess(server(), 'ftp'))).toEqual(['server', 'kind', 'connection', 'security', 'test', 'done']);
    expect(stepsOf(startAccess(server(), 'local'))).toEqual(['server', 'kind', 'folder', 'test', 'done']);
  });

  it('a database has the SSH step only through a tunnel', () => {
    const direct = startAccess(server(), 'mysql');
    expect(accessSteps(current(direct))).toEqual(['reach', 'database', 'test']);
    expect(accessSteps(current(setTunnelMode(direct, 'bastion')))).toEqual(['reach', 'ssh', 'database', 'test']);
  });

  it('each step validates its own fields', () => {
    const d = startAccess(server(), 'mysql');
    const errors = validate(d, [], undefined);
    expect(stepIssues('server', d, errors)).toEqual([]);
    expect(stepIssues('reach', d, errors)).toEqual([]);
    expect(stepIssues('database', d, errors).map((i) => i.field)).toEqual(['user', 'password']);
    expect(firstInvalidStep(d, errors, 'test')).toBe('database');
  });

  it('the server step needs an alias not taken and a valid host', () => {
    const d: WizardDraft = { ...emptyDraft(), server: { name: 'WEB-01', host: 'bad host', groupId: null } };
    const issues = stepIssues('server', d, validate(d, [{ id: 'a', name: 'web-01' }]));
    expect(issues).toEqual([
      { field: 'name', issue: 'taken' },
      { field: 'host', issue: 'invalid' },
    ]);
    // Its own name is not taken when editing it.
    expect(stepIssues('server', d, validate(d, [{ id: 'a', name: 'web-01' }], 'a')).map((i) => i.field)).toEqual(['host']);
  });

  it('touching a field shows its error while typing', () => {
    const a = emptyAccess('mysql');
    expect(touchedBy(a, { user: 'x' })).toEqual(['user']);
    expect(touchedBy(a, { tunnel: { ...a.tunnel, host: 'b', user: 'jump' } })).toEqual(['tunnelHost', 'tunnelUser']);
    expect(touchedBy(a, { tls: 'required' })).toEqual([]);
  });
});

describe('server wizard · deductions', () => {
  it('the port of each protocol and the user of the previous SSH login', () => {
    const d = withSftp();
    expect(current(startAccess(d, 'postgres')).port).toBe(5432);
    expect(current(startAccess(d, 'mongo')).port).toBe(27017);
    expect(current(startAccess(d, 'redis')).port).toBe(6379);
    const ftp = current(startAccess(d, 'ftp'));
    expect([ftp.port, ftp.user]).toEqual([21, 'deploy']);
    const docker = current(startAccess(d, 'docker'));
    expect([docker.docker.via, docker.user]).toEqual(['sftp', 'deploy']);
  });

  it('a database, FTP or Redis shares the SFTP login with a password', () => {
    const d = withSftp({ auth: 'password', password: 'pw' });
    expect(current(startAccess(d, 'mysql')).loginFrom).toBe('sftp');
    expect(current(startAccess(d, 'redis')).loginFrom).toBe('sftp');
    // With a key there is no password to share.
    expect(current(startAccess(withSftp(), 'mysql')).loginFrom).toBeNull();
  });

  it('this computer: Docker of this Mac, direct databases, SQLite from a local folder', () => {
    const local = server('localhost');
    expect(current(startAccess(local, 'docker')).docker.via).toBe('local');
    expect(current(startAccess(local, 'mysql')).tunnel.mode).toBe('none');
    const sqlite = startAccess(local, 'sqlite');
    expect([current(sqlite).kind, sqlite.sqlite]).toEqual(['local', true]);
    expect(current(startAccess(server(), 'sqlite')).kind).toBe('sftp');
  });

  it('a configured kind opens its saved values; SQLite is covered by SFTP', () => {
    const d = withSftp({ user: 'ana' });
    expect(choiceState(d, 'sftp')).toBe('configured');
    expect(choiceState(d, 'sqlite')).toBe('covered');
    expect(choiceState(d, 'ftp')).toBe('new');
    expect(current(startAccess(d, 'sftp')).user).toBe('ana');
    expect(current(editAccess(d, 'sftp')).user).toBe('ana');
  });
});

describe('server wizard · reuse of SFTP ↔ the SSH tunnel', () => {
  it('with an SFTP access, a database goes through the server with its login, preselected', () => {
    const d = startAccess(withSftp(), 'mysql');
    expect(current(d).tunnel).toMatchObject({ mode: 'server', useSftp: true });
    expect(derivesSftp(d)).toBe(false);
    const input = toServerInput(formOf(d, effective(d, 'all').accesses));
    expect(input.accesses.find((a) => a.kind === 'mysql')).toMatchObject({ tunnel: { via: 'server', credentials: 'sftp' } });
  });

  it('without SFTP, the SSH login of the tunnel is saved as the SFTP access', () => {
    let d = setTunnelMode(startAccess(server(), 'mysql'), 'server');
    d = {
      ...d,
      current: {
        ...current(d),
        user: 'backup',
        password: 'pw',
        tunnel: { ...current(d).tunnel, user: 'deploy', auth: 'password', password: 'ssh-pw', port: 2222 },
      },
    };
    expect(current(d).tunnel.useSftp).toBe(false);
    expect(derivesSftp(d)).toBe(true);
    expect(validate(d, []).access).toEqual({});

    const all = effective(d, 'all');
    expect(all.accesses.map((a) => a.kind)).toEqual(['sftp', 'mysql']);
    const input = toServerInput(formOf(d, all.accesses));
    expect(input.accesses).toEqual([
      { kind: 'sftp', port: 2222, user: 'deploy', auth: 'password', password: 'ssh-pw' },
      { kind: 'mysql', port: 3306, user: 'backup', tls: 'preferred', password: 'pw', tunnel: { via: 'server', credentials: 'sftp' } },
    ]);
    // Once saved, the database borrows the SFTP access it created.
    const saved = afterSave(d, all, false);
    expect(saved.current).toBeNull();
    expect(saved.saved.map((a) => a.kind)).toEqual(['sftp', 'mysql']);
  });

  it('"Probar SSH" saves only the SFTP access, and the database then borrows it', () => {
    let d = setTunnelMode(startAccess(server(), 'postgres'), 'server');
    d = { ...d, current: { ...current(d), tunnel: { ...current(d).tunnel, user: 'deploy' } } };
    const ssh = effective(d, 'ssh');
    expect(ssh.accesses.map((a) => a.kind)).toEqual(['sftp']);
    const after = afterSave(d, ssh, true);
    expect(after.saved.map((a) => a.kind)).toEqual(['sftp']);
    expect(current(after).tunnel).toMatchObject({ mode: 'server', useSftp: true });
    expect(derivesSftp(after)).toBe(false);
  });

  it('opting out keeps a login of its own; a bastion never becomes SFTP', () => {
    const d = setTunnelMode(startAccess(server(), 'mysql'), 'server');
    expect(derivesSftp({ ...d, tunnelAsSftp: false })).toBe(false);
    expect(derivesSftp(setTunnelMode(d, 'bastion'))).toBe(false);
  });

  it('with SFTP, turning its reuse off asks for an own login, prefilled with its user', () => {
    const d = startAccess(withSftp(), 'mysql');
    const own = { ...d, current: { ...current(d), tunnel: { ...current(d).tunnel, useSftp: false } } };
    expect(derivesSftp(own)).toBe(false);
    expect(current(setTunnelMode(setTunnelMode(own, 'none'), 'bastion')).tunnel.user).toBe('deploy');
  });

  it('a save point writes only what is saved, never a half-typed access', () => {
    const d = startAccess(withSftp(), 'ftp');
    expect(effective(d, 'saved').accesses.map((a) => a.kind)).toEqual(['sftp']);
    expect(effective(d, 'all').accesses.map((a) => a.kind)).toEqual(['sftp', 'ftp']);
  });
});
