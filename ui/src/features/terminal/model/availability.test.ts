import { describe, expect, it } from 'vitest';
import { availabilityOf, reasonKey } from './availability';

describe('terminal availability', () => {
  const targets = [
    { serverId: 'a', kind: 'ssh' as const, unavailable: null },
    { serverId: 'b', kind: null, unavailable: 'ftpOnly' as const },
    { serverId: 'c', kind: 'local' as const, unavailable: null },
  ];

  it('follows the targets of the backend', () => {
    expect(availabilityOf(targets, 'a')).toEqual({ state: 'available', kind: 'ssh' });
    expect(availabilityOf(targets, 'c')).toEqual({ state: 'available', kind: 'local' });
    expect(availabilityOf(targets, 'b')).toEqual({ state: 'unavailable', reason: 'ftpOnly' });
    // A server the backend does not list (just removed) cannot open one.
    expect(availabilityOf(targets, 'zz')).toEqual({ state: 'unavailable', reason: 'noShell' });
    expect(availabilityOf(undefined, 'a')).toEqual({ state: 'loading' });
  });

  it('names the reason of a disabled button', () => {
    expect(reasonKey({ state: 'available', kind: 'ssh' })).toBeNull();
    expect(reasonKey({ state: 'loading' })).toBe('unavailable.loading');
    expect(reasonKey({ state: 'unavailable', reason: 'ftpOnly' })).toBe('unavailable.ftpOnly');
  });
});
