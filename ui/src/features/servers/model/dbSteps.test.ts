import { describe, expect, it } from 'vitest';
import { dbAccessSteps } from './dbSteps';
import { emptyAccess, withTunnelMode } from './form';
import { validateAccess } from './validation';

describe('dbAccessSteps', () => {
  it('a direct access has no SSH step', () => {
    const a = { ...emptyAccess('mysql'), user: 'backup', password: 'pw' };
    expect(dbAccessSteps(a, validateAccess(a, 'create'), false)).toEqual([
      { id: 'reach', done: true },
      { id: 'database', done: true },
      { id: 'test', done: false },
    ]);
  });

  it('through the server itself with the SFTP login, the SSH step needs nothing else', () => {
    const a = { ...emptyAccess('postgres'), user: 'backup', password: 'pw' };
    const on = { ...a, tunnel: withTunnelMode(a.tunnel, 'server', true) };
    expect(dbAccessSteps(on, validateAccess(on, 'create'), true).map((s) => [s.id, s.done])).toEqual([
      ['reach', true],
      ['ssh', true],
      ['database', true],
      ['test', true],
    ]);
  });

  it('its own login is done once valid and its host key is confirmed', () => {
    const a = { ...emptyAccess('mysql'), password: 'pw' };
    const own = { ...a, tunnel: { ...withTunnelMode(a.tunnel, 'bastion', true), user: 'jump' } };
    const steps = (x: typeof own) => dbAccessSteps(x, validateAccess(x, 'create'), false);
    // No bastion host and no database user yet.
    expect(steps(own).map((s) => s.done)).toEqual([false, false, false, false]);
    const filled = { ...own, user: 'backup', tunnel: { ...own.tunnel, host: 'bastion.example.com' } };
    expect(steps(filled).map((s) => s.done)).toEqual([true, false, true, false]);
    const trusted = { ...filled, tunnel: { ...filled.tunnel, hostKey: 'SHA256:abc' } };
    expect(steps(trusted).map((s) => s.done)).toEqual([true, true, true, false]);
  });
});
