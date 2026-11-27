import { describe, expect, it } from 'vitest';
import { initials, laneColor } from './colors';
import { checkoutName, refsByCommit } from './refs';

describe('refs and colours', () => {
  it('groups refs by commit, locals first', () => {
    const map = refsByCommit([
      { name: 'v1.0', kind: 'tag', target: 'a' },
      { name: 'origin/main', kind: 'remote', target: 'a' },
      { name: 'main', kind: 'local', target: 'a' },
      { name: 'dev', kind: 'local', target: 'b' },
    ]);
    expect(map.get('a')?.map((r) => r.name)).toEqual(['main', 'origin/main', 'v1.0']);
    expect(map.get('b')).toHaveLength(1);
  });

  it('checks out a remote branch by its local name; tags are not branches', () => {
    expect(checkoutName({ name: 'origin/feature/x', kind: 'remote', target: 'a' })).toBe('feature/x');
    expect(checkoutName({ name: 'main', kind: 'local', target: 'a' })).toBe('main');
    expect(checkoutName({ name: 'v1', kind: 'tag', target: 'a' })).toBeNull();
  });

  it('cycles the lane palette and makes initials', () => {
    expect(laneColor(0)).toBe('var(--identity-8)');
    expect(laneColor(12)).toBe(laneColor(0));
    expect(laneColor(1)).not.toBe(laneColor(0));
    expect(initials('Ana García')).toBe('AG');
    expect(initials('deploy')).toBe('DE');
    expect(initials('')).toBe('?');
  });
});
