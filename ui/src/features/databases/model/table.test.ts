import { describe, expect, it } from 'vitest';
import type { CoveringPlanDto, DatabaseListDto } from '@/lib/contracts-databases';
import { NO_DB_FILTERS, accessKey, buildRows, filterDbRows, lastCopy, nextCopy, sortDbRows, type AccessLive, type DbRowServer } from './table';

const plan = (id: string, over: Partial<CoveringPlanDto> = {}): CoveringPlanDto => ({ id, name: id, lineState: 'healthy', enabled: true, ...over });

const list: DatabaseListDto = {
  accesses: [
    { serverId: 'web', access: 'mysql', engine: 'mysql', engineVersion: '8.4.3', tunnel: false },
    { serverId: 'crm', access: 'postgres', engine: 'postgres', tunnel: true },
  ],
  covered: [
    { serverId: 'web', access: 'mysql', engine: 'mysql', database: 'shop', plans: [plan('p1', { lastRun: { at: '2026-11-27T03:15:00Z', outcome: 'succeeded', durationMs: 1 }, nextRunAt: '2026-11-29T03:15:00Z' })] },
    { serverId: 'crm', access: 'postgres', engine: 'postgres', database: 'crm', plans: [plan('p2')] },
    { serverId: 'web', access: 'docker', engine: 'postgres', database: 'app', container: 'app-db', plans: [plan('p3')] },
  ],
};
const servers = new Map<string, DbRowServer>([
  ['web', { id: 'web', name: 'web-01', identity: undefined, groupId: 'g1' }],
  ['crm', { id: 'crm', name: 'crm-db', identity: undefined }],
]);

describe('databases table', () => {
  it('joins the live list of each access with what the tasks cover', () => {
    const live = new Map<string, AccessLive>([
      [accessKey('web', 'mysql'), { kind: 'ok', databases: [{ name: 'shop', sizeBytes: 100, tableCount: 42 }, { name: 'wordpress', sizeBytes: 50 }] }],
      [accessKey('crm', 'postgres'), { kind: 'error', message: 'sin conexión' }],
    ]);
    const rows = buildRows(list, live, servers);
    expect(rows.map((r) => [r.key, r.live.kind, r.plans.length])).toEqual([
      ['web/mysql/shop', 'ok', 1],
      ['web/mysql/wordpress', 'ok', 0],
      ['crm/postgres/crm', 'error', 1],
      ['web/docker/app@app-db', 'none', 1],
    ]);
    expect(rows[0]?.engineVersion).toBe('8.4.3');
  });

  it('stands for an access that is still listing with one row', () => {
    const rows = buildRows({ accesses: [{ serverId: 'x', access: 'mysql', engine: 'mysql', tunnel: false }], covered: [] }, new Map(), servers);
    expect(rows.map((r) => [r.key, r.database, r.live.kind])).toEqual([['x/mysql', '', 'loading']]);
  });

  it('filters "sin copia", engine and search, and sorts by size with the unknown last', () => {
    const live = new Map<string, AccessLive>([[accessKey('web', 'mysql'), { kind: 'ok', databases: [{ name: 'shop', sizeBytes: 100 }, { name: 'wordpress', sizeBytes: 500 }] }]]);
    const rows = buildRows(list, live, servers);
    expect(filterDbRows(rows, { ...NO_DB_FILTERS, uncovered: true }).map((r) => r.database)).toEqual(['wordpress']);
    expect(filterDbRows(rows, { ...NO_DB_FILTERS, engines: ['postgres'] }).map((r) => r.database)).toEqual(['crm', 'app']);
    expect(filterDbRows(rows, { ...NO_DB_FILTERS, search: 'APP-DB' }).map((r) => r.database)).toEqual(['app']);
    expect(sortDbRows(rows, { key: 'size', desc: true }).map((r) => r.database).slice(0, 2)).toEqual(['wordpress', 'shop']);
    expect(lastCopy(rows[0] ?? { plans: [] })).toBe('2026-11-27T03:15:00Z');
    expect(nextCopy(rows[0] ?? { plans: [] })).toBe('2026-11-29T03:15:00Z');
  });
});
