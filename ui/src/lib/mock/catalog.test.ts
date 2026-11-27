import { describe, expect, it } from 'vitest';
import type { ActivityDto, VersionDto } from '../contracts';
import { matchesActivity, matchesVersion, page } from './catalog';

const v = (over: Partial<VersionDto>): VersionDto => ({
  id: 'v1', planId: 'plan-shop', planName: 'shop (MySQL)', serverId: 'srv-web-01', serverName: 'web-01', kind: 'database',
  createdAt: '2026-11-26T03:15:00.000Z', file: '2026-11-26_031500.zip', absolutePath: '~/ArkaBackups/web-01/db-shop/2026-11-26_031500.zip',
  originalSize: 1, storedSize: 1, sha256: '9f2ce41a00', durationMs: 1, contents: '42 tablas', pinned: false, status: 'available',
  trigger: 'scheduled', warnings: 0, ...over,
});

describe('ListVersions filter', () => {
  it('filters by server, task and kind (empty = any)', () => {
    expect(matchesVersion(v({}), {})).toBe(true);
    expect(matchesVersion(v({}), { serverIds: ['srv-api-02'] })).toBe(false);
    expect(matchesVersion(v({}), { planIds: ['plan-shop', 'plan-www'], kinds: ['database'] })).toBe(true);
    expect(matchesVersion(v({}), { kinds: ['files'] })).toBe(false);
  });
  it('"pinned" means available and protected; statuses are ORed', () => {
    expect(matchesVersion(v({ pinned: true }), { statuses: ['pinned'] })).toBe(true);
    expect(matchesVersion(v({}), { statuses: ['pinned'] })).toBe(false);
    expect(matchesVersion(v({ status: 'deleted' }), { statuses: ['pinned', 'deleted'] })).toBe(true);
    expect(matchesVersion(v({ status: 'corrupt' }), { statuses: ['available'] })).toBe(false);
  });
  it('uses [from, to) on createdAt', () => {
    expect(matchesVersion(v({}), { from: '2026-11-26T03:15:00.000Z', to: '2026-11-27T00:00:00.000Z' })).toBe(true);
    expect(matchesVersion(v({}), { to: '2026-11-26T03:15:00.000Z' })).toBe(false);
  });
  it('searches task, server, file, contents and the SHA-256 prefix, ignoring accents and case', () => {
    expect(matchesVersion(v({}), { search: 'SHOP' })).toBe(true);
    expect(matchesVersion(v({}), { search: '9f2c' })).toBe(true);
    expect(matchesVersion(v({ contents: '42 tablas · índices' }), { search: 'indices' })).toBe(true);
    expect(matchesVersion(v({}), { search: 'crm' })).toBe(false);
  });
});

describe('ListActivity filter', () => {
  const a: ActivityDto = { id: 1, ts: '2026-11-26T10:00:00.000Z', category: 'run', level: 'error', serverId: 'srv-crm-db', planId: 'plan-crm', message: 'La copia de crm falló' };
  it('filters by category, level, server and task', () => {
    expect(matchesActivity(a, { categories: ['run', 'health'], levels: ['error'] })).toBe(true);
    expect(matchesActivity(a, { levels: ['info'] })).toBe(false);
    expect(matchesActivity({ ...a, serverId: undefined }, { serverIds: ['srv-crm-db'] })).toBe(false);
    expect(matchesActivity(a, { planIds: ['plan-crm'], search: 'fallo' })).toBe(true);
  });
});

describe('paging', () => {
  it('slices and reports the total', () => {
    expect(page([1, 2, 3, 4, 5], { offset: 2, limit: 2 })).toEqual({ items: [3, 4], total: 5, offset: 2 });
  });
});
