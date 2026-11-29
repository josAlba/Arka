import { describe, expect, it } from 'vitest';
import type { CoveringPlanDto, DatabaseListDto } from '@/lib/contracts-databases';
import { NO_DB_FILTERS, accessKey, buildRows, rowName, filterDbRows, lastCopy, nextCopy, sortDbRows, type AccessLive, type DbRowServer } from './table';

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

  it('lists MongoDB and Redis live and the SQLite files of the tasks with their last size', () => {
    const more: DatabaseListDto = {
      accesses: [
        { serverId: 'web', access: 'mongo', engine: 'mongodb', tunnel: false },
        { serverId: 'web', access: 'redis', engine: 'redis', tunnel: false },
      ],
      covered: [
        { serverId: 'web', access: 'sftp', engine: 'sqlite', database: 'app.db', path: '/srv/a/app.db', sizeBytes: 4096, itemCount: 3, plans: [plan('s1')] },
        { serverId: 'web', access: 'sftp', engine: 'sqlite', database: 'app.db', path: '/srv/b/app.db', plans: [plan('s2')] },
        { serverId: 'web', access: 'redis', engine: 'redis', database: 'redis', plans: [plan('r1')] },
      ],
    };
    const live = new Map<string, AccessLive>([
      [accessKey('web', 'mongo'), { kind: 'ok', databases: [{ name: '*', sizeBytes: 30 }, { name: 'shop', sizeBytes: 30 }] }],
      [accessKey('web', 'redis'), { kind: 'error', message: 'NOAUTH' }],
    ]);
    const rows = buildRows(more, live, servers);
    expect(rows.map((r) => [r.key, r.engine, r.live.kind, r.plans.length])).toEqual([
      ['web/mongo/*', 'mongodb', 'ok', 0],
      ['web/mongo/shop', 'mongodb', 'ok', 0],
      ['web/redis/redis', 'redis', 'error', 1],
      ['web/sftp//srv/a/app.db', 'sqlite', 'ok', 1],
      ['web/sftp//srv/b/app.db', 'sqlite', 'none', 1],
    ]);
    expect(rows[3]?.live).toEqual({ kind: 'ok', sizeBytes: 4096, tableCount: 3 });
    expect(rowName(rows[3] ?? { database: '' })).toBe('/srv/a/app.db');
    expect(filterDbRows(rows, { ...NO_DB_FILTERS, engines: ['sqlite'] })).toHaveLength(2);
  });
});
