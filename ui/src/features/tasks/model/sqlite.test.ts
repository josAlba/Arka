import { describe, expect, it } from 'vitest';
import { accessFor, draftFromPlan, draftToSource, initialDraft, kindsOf, suggestName } from './draft';
import { looksLikeSqlite, parentOf } from './sqlite';
import { draftReducer } from '../hooks/useWizardDraft';
import type { PlanDto } from '@/lib/contracts';

describe('SQLite sources', () => {
  it('recognises the usual extensions and folders', () => {
    expect(looksLikeSqlite('app.db')).toBe(true);
    expect(looksLikeSqlite('Notas.SQLITE')).toBe(true);
    expect(looksLikeSqlite('data.sqlite3')).toBe(true);
    expect(looksLikeSqlite('db')).toBe(false);
    expect(looksLikeSqlite('dump.sql')).toBe(false);
    expect(parentOf('/srv/app/data/app.db')).toBe('/srv/app/data');
    expect(parentOf('/app.db')).toBe('/');
  });

  it('a server with only SFTP or this computer offers database files', () => {
    expect(kindsOf(['sftp'])).toEqual(['database', 'files']);
    expect(accessFor('database', ['sftp'])).toBeNull();
    expect(accessFor('database', ['sftp', 'mysql'], true)).toBe('sftp');
    expect(accessFor('database', ['local'], true)).toBe('local');
    expect(accessFor('database', ['ftp'], true)).toBeNull();
  });

  it('the path names the database and becomes the file of the source', () => {
    let d = draftReducer({ ...initialDraft('srv'), kind: 'database' }, { type: 'sqlite', on: true });
    d = draftReducer(d, { type: 'sqlitePath', path: '/srv/app/data/app.db' });
    expect(d.database).toBe('app.db');
    expect(suggestName(d, ['sftp'])).toBe('app.db (SQLite)');
    expect(draftToSource(d, ['sftp'])).toEqual({
      kind: 'database',
      access: 'sftp',
      database: 'app.db',
      selection: { all: true, tables: [], structureOnly: [] },
      file: { path: '/srv/app/data/app.db' },
    });
    // Back from a stored task.
    const source = draftToSource(d, ['sftp']);
    if (!source) throw new Error('source expected');
    const plan = {
      id: 'p1',
      name: 'app.db (SQLite)',
      serverId: 'srv',
      serverName: 'web-01',
      source,
      schedule: { kind: 'manual' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: true,
      createdAt: '2026-01-01T00:00:00Z',
      lineState: 'pending',
      versionsKept: 0,
      storedBytes: 0,
    } satisfies PlanDto;
    const back = draftFromPlan(plan);
    expect(back.sqlite).toBe(true);
    expect(back.sqlitePath).toBe('/srv/app/data/app.db');
    // Leaving SQLite forgets the file.
    expect(draftReducer(d, { type: 'sqlite', on: false }).database).toBeNull();
  });
});
