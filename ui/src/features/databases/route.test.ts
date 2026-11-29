import { describe, expect, it } from 'vitest';
import { hashOf, parseHash } from '@/app/router';
import { createPreset, databaseParam, parseDatabaseParam } from './hooks';

describe('database detail route', () => {
  it('round-trips a database, one in a container and the path of a SQLite file', () => {
    const cases = [
      { serverId: 's1', access: 'mysql', database: 'shop' },
      { serverId: 's1', access: 'docker', database: 'app', container: 'app-db' },
      { serverId: 's1', access: 'sftp', database: '/srv/app/data.db' },
      { serverId: 's1', access: 'mongo', database: '*' },
    ];
    for (const c of cases) {
      const param = databaseParam(c.serverId, c.access, c.database, c.container);
      expect(parseDatabaseParam(parseHash(hashOf('databases', param)).param ?? '')).toEqual(c);
    }
  });

  it('preselects the engine or the SQLite file for «Crear tarea»', () => {
    expect(createPreset({ access: 'redis', database: 'redis' })).toEqual({ database: 'redis', access: 'redis' });
    expect(createPreset({ access: 'sftp', database: 'data.db', path: '/srv/app/data.db' })).toEqual({ database: 'data.db', sqlitePath: '/srv/app/data.db' });
  });
});
