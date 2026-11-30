import { describe, expect, it } from 'vitest';
import { defaultTarget, originalRoot } from '@/features/restore/model/draft';
import { databaseLabel, dumpEntryName, pausedBy, selectsTables, volumeUsers } from './sources';

describe('extra sources', () => {
  it('lists the users of a volume, running ones first', () => {
    const v = { users: [{ name: 'b-old', running: false }, { name: 'shop-web', running: true }, { name: 'a-worker', running: true }] };
    expect(volumeUsers(v)).toBe('a-worker, shop-web, b-old');
    expect(pausedBy(v)).toEqual(['shop-web', 'a-worker']);
  });

  it('names the whole MongoDB instance and the dump files', () => {
    expect(databaseLabel('mongo', '*', 'Toda la instancia')).toBe('Toda la instancia');
    expect(databaseLabel('mysql', '*', 'Toda la instancia')).toBe('*');
    expect(dumpEntryName('mongodb', 'shop')).toBe('shop.archive.gz');
    expect(dumpEntryName('mongodb', '*')).toBe('all.archive.gz');
    expect(dumpEntryName('redis', 'redis')).toBe('dump.rdb');
    expect(dumpEntryName('mysql', 'shop')).toBe('shop.sql');
    expect(selectsTables('redis')).toBe(false);
    expect(selectsTables('mongo')).toBe(true);
  });
});

describe('restore of the new sources', () => {
  it('Redis is a guided restore that replaces nothing; a volume goes back to its folder', () => {
    const t = defaultTarget({ kind: 'database', title: 'redis', access: 'redis' }, 'srv', undefined);
    expect(t).toMatchObject({ kind: 'database', mode: 'createNew', newName: 'redis' });
    // Like every database, a MongoDB one starts as a new database (nothing is replaced).
    expect(defaultTarget({ kind: 'database', title: 'shop', access: 'mongo' }, 'srv', undefined)).toMatchObject({ mode: 'createNew', nameTouched: false });
    expect(originalRoot({ access: 'docker', title: 'shop_uploads' })).toBe('/var/lib/docker/volumes/shop_uploads/_data');
    expect(originalRoot({ access: 'sftp', title: '/var/www' })).toBe('/var/www');
  });
});
