/** The task wizard and the server form with the new sources (RF-56, RF-57, RF-58). */
import { describe, expect, it } from 'vitest';
import { accessFromConfig, emptyAccess, toAccessInput } from '@/features/servers/model/form';
import { validateAccess } from '@/features/servers/model/validation';
import { draftReducer } from '@/features/tasks/hooks/useWizardDraft';
import { databaseAccesses, draftAccess, draftFromPlan, draftToSource, initialDraft, suggestName, type WizardDraft } from '@/features/tasks/model/draft';
import { validateResourceStep } from '@/features/tasks/model/validation';
import type { AccessKind, PlanDto } from '@/lib/contracts';

const DATA: AccessKind[] = ['mongo', 'redis', 'sftp', 'docker'];

describe('task wizard', () => {
  it('chooses the database engine of a server with several', () => {
    expect(databaseAccesses(DATA)).toEqual(['mongo', 'redis']);
    let d: WizardDraft = { ...initialDraft('srv'), database: 'shop' };
    expect(draftAccess(d, DATA)).toBe('mongo');
    d = draftReducer(d, { type: 'dbAccess', access: 'redis' });
    expect(d.database).toBeNull();
    d = draftReducer(d, { type: 'database', database: 'redis' });
    expect(draftAccess(d, DATA)).toBe('redis');
    // An RDB is always whole, whatever the draft says.
    expect(draftToSource({ ...d, allTables: false, tables: ['db0'], structureOnly: ['db0'] }, DATA)).toEqual({
      kind: 'database',
      access: 'redis',
      database: 'redis',
      selection: { all: true, tables: [], structureOnly: [] },
    });
    expect(suggestName(d, DATA)).toBe('redis (Redis)');
  });

  it('builds a MongoDB source without "structure only"', () => {
    const d = { ...initialDraft('srv'), database: 'shop', allTables: false, tables: ['orders'], structureOnly: ['orders'] };
    expect(draftToSource(d, DATA)).toEqual({
      kind: 'database',
      access: 'mongo',
      database: 'shop',
      selection: { all: false, tables: ['orders'], structureOnly: [] },
    });
  });

  it('copies a Docker volume through the Docker access', () => {
    let d = draftReducer(initialDraft('srv'), { type: 'dockerVolume', volume: { name: '', pauseContainers: false } });
    expect(d.kind).toBe('files');
    expect(draftAccess(d, DATA)).toBe('docker');
    expect(validateResourceStep(d, { accesses: DATA })).toEqual(['volumeRequired']);
    d = draftReducer(d, { type: 'dockerVolume', volume: { name: 'shop_uploads', pauseContainers: true } });
    expect(validateResourceStep(d, { accesses: DATA })).toEqual([]);
    const source = draftToSource(d, DATA);
    expect(source).toMatchObject({ kind: 'files', access: 'docker', root: '', dockerVolume: { name: 'shop_uploads', pauseContainers: true } });
    expect(suggestName(d, DATA)).toBe('shop_uploads (Docker)');
    // Without a Docker access there is nothing to copy it with.
    expect(draftAccess(d, ['sftp'])).toBeNull();
    // Back to a folder.
    d = draftReducer(d, { type: 'dockerVolume', volume: null });
    expect(d.dockerVolume).toBeNull();
    expect(draftAccess(d, DATA)).toBe('sftp');
  });

  it('loads a stored volume task back', () => {
    const plan = {
      serverId: 'srv',
      name: 'v',
      enabled: true,
      source: {
        kind: 'files',
        access: 'docker',
        root: '/var/lib/docker/volumes/x/_data',
        include: [],
        exclude: [],
        followSymlinks: false,
        preserveMetadata: true,
        dockerVolume: { name: 'x', pauseContainers: true },
      },
      schedule: { kind: 'manual' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
    } as unknown as PlanDto; // a partial fixture: only what the draft reads
    expect(draftFromPlan(plan).dockerVolume).toEqual({ name: 'x', pauseContainers: true });
  });
});

describe('server form', () => {
  it('MongoDB: a database access with its authentication database and no "preferred" TLS', () => {
    const a = { ...emptyAccess('mongo'), user: 'backup', password: 'pw', authSource: ' admin2 ' };
    expect(a.port).toBe(27017);
    expect(a.tls).toBe('disabled');
    expect(toAccessInput(a)).toEqual({ kind: 'mongo', port: 27017, user: 'backup', tls: 'disabled', password: 'pw', authSource: 'admin2' });
    expect(validateAccess({ ...a, password: '' }, 'create').password).toBe('required');
    const back = accessFromConfig({ kind: 'mongo', port: 27018, user: 'u', tls: 'preferred', hasSecret: true, authSource: 'admin' });
    expect(back.tls).toBe('disabled');
  });

  it('Redis: user and password are optional; an empty password can be removed', () => {
    const a = emptyAccess('redis');
    expect(validateAccess(a, 'create')).toEqual({});
    expect(toAccessInput(a)).toEqual({ kind: 'redis', port: 6379, copy: 'ssh' });
    expect(toAccessInput({ ...a, user: 'backup', password: 'pw', redisCopy: 'network' })).toEqual({
      kind: 'redis',
      port: 6379,
      user: 'backup',
      password: 'pw',
      copy: 'network',
    });
    expect(toAccessInput({ ...a, hasSecret: true, clearPassword: true })).toMatchObject({ password: '' });
    expect(accessFromConfig({ kind: 'redis', port: 6380, hasSecret: true, copy: 'network' }).redisCopy).toBe('network');
  });
});
