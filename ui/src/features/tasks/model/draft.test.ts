import { describe, expect, it } from 'vitest';
import type { PlanDto } from '@/lib/contracts';
import { accessFor, canEditSelection, draftAccess, draftFromPlan, draftToInput, draftToUpdate, initialDraft, kindsOf, presetDraft, suggestName, uniqueName } from './draft';

const server = { id: 's1', accesses: ['mysql', 'sftp'] as PlanDto['source']['access'][] };

describe('kinds and accesses', () => {
  it('derives the kinds a server can provide', () => {
    expect(kindsOf(['mysql'])).toEqual(['database']);
    // SFTP and this computer also reach SQLite files.
    expect(kindsOf(['sftp', 'local'])).toEqual(['database', 'files']);
    expect(kindsOf(['ftp'])).toEqual(['files']);
    expect(kindsOf(['mysql', 'sftp'])).toEqual(['database', 'files']);
    expect(accessFor('files', ['mysql', 'local'])).toBe('local');
    expect(accessFor('database', ['sftp'])).toBeNull();
    expect(accessFor('database', ['sftp'], true)).toBe('sftp');
  });
  it('suggests "title (ACCESS)"', () => {
    expect(suggestName({ ...initialDraft('s1'), database: 'shop' }, ['mysql'])).toBe('shop (MySQL)');
    expect(suggestName({ ...initialDraft('s1'), kind: 'files', root: '/var/www' }, ['sftp'])).toBe('/var/www (SFTP)');
    expect(suggestName(initialDraft('s1'), ['mysql'])).toBe('');
  });
  it('makes the suggestion unique on the server', () => {
    expect(uniqueName('shop (MySQL)', ['Shop (MySQL)', 'shop (MySQL) 2'])).toBe('shop (MySQL) 3');
    expect(uniqueName('www', ['shop'])).toBe('www');
  });
});

describe('draft → contract', () => {
  it('builds a database PlanInputDto with a partial selection', () => {
    const d = { ...initialDraft('s1'), database: 'shop', allTables: false, tables: ['orders', 'users'], structureOnly: ['users'], name: ' shop (MySQL) ' };
    const input = draftToInput(d, server);
    expect(input).toMatchObject({
      name: 'shop (MySQL)',
      serverId: 's1',
      source: { kind: 'database', access: 'mysql', database: 'shop', selection: { all: false, tables: ['orders', 'users'], structureOnly: ['users'] } },
      schedule: { kind: 'cron', expression: '15 3 * * *' },
      enabled: true,
    });
  });
  it('builds a files source and drops empty globs', () => {
    const d = { ...initialDraft('s1'), kind: 'files' as const, root: ' /var/www ', include: ['*.php', ' '], exclude: ['*.log'], name: 'www' };
    expect(draftToInput(d, server)?.source).toEqual({
      kind: 'files',
      access: 'sftp',
      root: '/var/www',
      include: ['*.php'],
      exclude: ['*.log'],
      followSymlinks: false,
      preserveMetadata: true,
      respectArkaignore: true,
      respectGitignore: false,
    });
  });
  it('returns null without a usable source', () => {
    expect(draftToInput({ ...initialDraft('s1'), database: null }, server)).toBeNull();
    expect(draftToInput({ ...initialDraft('s1'), kind: 'files', root: '/x' }, { id: 's1', accesses: ['mysql'] })).toBeNull();
  });
});

describe('plan → draft → update (edit round trip)', () => {
  it('keeps schedule, retention, options and selection', () => {
    const plan = {
      id: 'p1',
      name: 'api (MariaDB)',
      serverId: 's1',
      serverName: 'api-02',
      source: { kind: 'database', access: 'mysql', database: 'api', selection: { all: false, tables: ['events'], structureOnly: [] } },
      schedule: { kind: 'interval', everyMinutes: 360 },
      retention: { gfs: { daily: 7, weekly: 4, monthly: 6, yearly: 1 }, minKeep: 3 },
      options: { method: 'zstd', compressionLevel: 7, timeoutMinutes: 30, retries: 1 },
      enabled: false,
      createdAt: '2026-01-01T00:00:00Z',
      lineState: 'disabled',
      versionsKept: 3,
      storedBytes: 1,
    } satisfies PlanDto;
    const d = draftFromPlan(plan);
    expect(d.nameTouched).toBe(true);
    expect(d.tables).toEqual(['events']);
    expect(d.schedule).toEqual({ mode: 'interval', hours: 6 });
    expect(draftToUpdate(d)).toEqual({
      name: 'api (MariaDB)',
      schedule: { kind: 'interval', everyMinutes: 360 },
      retention: plan.retention,
      options: plan.options,
      enabled: false,
      // Without targets a task keeps copies only on Este Mac (SDD §6.11).
      targets: [{ destinationId: '00000000-0000-7000-8000-000000000001', role: 'primary' }],
    });
  });
});

describe('editing the selection of a files task', () => {
  it('sends its globs and ignore files, never for a database or a Docker volume', () => {
    const files = { ...initialDraft('s1'), kind: 'files' as const, root: '/var/www', include: ['src/**', ' '], exclude: ['cache/'], respectGitignore: true };
    expect(canEditSelection(files)).toBe(true);
    expect(draftToUpdate(files).fileSelection).toEqual({ include: ['src/**'], exclude: ['cache/'], respectArkaignore: true, respectGitignore: true });
    expect(draftToUpdate(initialDraft('s1')).fileSelection).toBeUndefined();
    const volume = { ...files, dockerVolume: { name: 'db-data', pauseContainers: false } };
    expect(canEditSelection(volume)).toBe(false);
    expect(draftToUpdate(volume).fileSelection).toBeUndefined();
  });
});

describe('a database already chosen (Bases de datos)', () => {
  it('preselects its engine, or its SQLite file', () => {
    const accesses: PlanDto['source']['access'][] = ['mysql', 'mongo', 'sftp'];
    const mongo = presetDraft('s1', { database: 'shop', access: 'mongo' });
    expect(mongo.database).toBe('shop');
    expect(draftAccess(mongo, accesses)).toBe('mongo');
    const sqlite = presetDraft('s1', { database: 'app.db', sqlitePath: '/srv/app/app.db' });
    expect(sqlite).toMatchObject({ sqlite: true, sqlitePath: '/srv/app/app.db', database: 'app.db' });
    expect(draftAccess(sqlite, accesses)).toBe('sftp');
  });
});
