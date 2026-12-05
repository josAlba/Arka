import { describe, expect, it } from 'vitest';
import type { PlanDto } from '@/lib/contracts';
import { initialDraft, type WizardDraft } from './draft';
import { firstInvalidStep, stepIssues, validateDestinationsStep, validateOptionsStep, validateResourceStep, validateRetentionStep, validateScheduleStep, validateServerStep } from './validation';

const NOW = Date.parse('2026-11-26T12:00:00Z');
const plans: Pick<PlanDto, 'id' | 'name' | 'serverId'>[] = [{ id: 'p1', name: 'shop (MySQL)', serverId: 's1' }];

function draft(patch: Partial<WizardDraft> = {}): WizardDraft {
  return { ...initialDraft('s1'), database: 'shop', name: 'mi tarea', ...patch };
}

describe('server step', () => {
  it('requires a server', () => {
    expect(validateServerStep({ ...initialDraft(), serverId: null })).toEqual(['serverRequired']);
    expect(validateServerStep(draft())).toEqual([]);
  });
});

describe('resource step', () => {
  it('needs an access for the kind', () => {
    expect(validateResourceStep(draft({ kind: 'files' }), { accesses: ['mysql'] })).toEqual(['kindUnavailable']);
  });
  it('database: a database and at least one table', () => {
    expect(validateResourceStep(draft({ database: null }), { accesses: ['mysql'] })).toEqual(['databaseRequired']);
    expect(validateResourceStep(draft({ allTables: false, tables: [] }), { accesses: ['mysql'] })).toEqual(['noTables']);
    expect(validateResourceStep(draft({ allTables: false, tables: ['orders'] }), { accesses: ['mysql'] })).toEqual([]);
    expect(validateResourceStep(draft(), { accesses: ['mysql'] })).toEqual([]);
  });
  it('files: absolute root, valid globs and something selected', () => {
    const files = (patch: Partial<WizardDraft>) => draft({ kind: 'files', root: '/var/www', include: [], exclude: [], ...patch });
    expect(validateResourceStep(files({ root: '' }), { accesses: ['sftp'] })).toEqual(['rootRequired']);
    expect(validateResourceStep(files({ root: 'var/www' }), { accesses: ['sftp'] })).toEqual(['rootRelative']);
    expect(validateResourceStep(files({ include: ['{a,b'] }), { accesses: ['sftp'] })).toEqual(['badGlob']);
    expect(validateResourceStep(files({}), { accesses: ['sftp'], selectedFiles: 0 })).toEqual(['noFiles']);
    expect(validateResourceStep(files({}), { accesses: ['sftp'], selectedFiles: 12 })).toEqual([]);
  });
  it('files: accepts Windows drive roots', () => {
    const files = (root: string) => draft({ kind: 'files', root, include: [], exclude: [] });
    expect(validateResourceStep(files('C:\\datos'), { accesses: ['local'], selectedFiles: 12 })).toEqual([]);
    expect(validateResourceStep(files('C:/datos'), { accesses: ['local'], selectedFiles: 12 })).toEqual([]);
    expect(validateResourceStep(files('C:'), { accesses: ['local'], selectedFiles: 12 })).toEqual(['rootRelative']);
  });
  it('sqlite: accepts Windows drive paths and rejects relative ones', () => {
    const sqlite = (path: string) => draft({ kind: 'database', sqlite: true, sqlitePath: path, allTables: true });
    expect(validateResourceStep(sqlite('C:\\datos\\app.db'), { accesses: ['local'] })).toEqual([]);
    expect(validateResourceStep(sqlite('C:/datos/app.db'), { accesses: ['local'] })).toEqual([]);
    expect(validateResourceStep(sqlite('datos\\app.db'), { accesses: ['local'] })).toEqual(['rootRelative']);
  });
});

describe('schedule step', () => {
  it('weekly needs days', () => {
    expect(validateScheduleStep(draft({ schedule: { mode: 'weekly', days: [], hour: 3, minute: 0 } }), NOW)).toEqual(['noDays']);
    expect(validateScheduleStep(draft(), NOW)).toEqual([]);
  });
  it('maps cron issues and the 5-minute rule', () => {
    expect(validateScheduleStep(draft({ schedule: { mode: 'cron', expression: '* * *' } }), NOW)).toEqual(['cronFields']);
    expect(validateScheduleStep(draft({ schedule: { mode: 'cron', expression: '61 * * * *' } }), NOW)).toEqual(['cronRange']);
    expect(validateScheduleStep(draft({ schedule: { mode: 'cron', expression: 'a b c d e' } }), NOW)).toEqual(['cronSyntax']);
    expect(validateScheduleStep(draft({ schedule: { mode: 'cron', expression: '*/2 * * * *' } }), NOW)).toEqual(['tooFrequent']);
    expect(validateScheduleStep(draft({ schedule: { mode: 'cron', expression: '*/5 * * * *' } }), NOW)).toEqual([]);
    expect(validateScheduleStep(draft({ schedule: { mode: 'interval', hours: 0.05 } }), NOW)).toEqual(['tooFrequent']);
    expect(validateScheduleStep(draft({ schedule: { mode: 'manual' } }), NOW)).toEqual([]);
  });
});

describe('retention step', () => {
  it('rejects empty GFS, zero minimum and bad sizes', () => {
    expect(validateRetentionStep(draft({ retention: { keepLast: 7, minKeep: 1 } }))).toEqual([]);
    expect(validateRetentionStep(draft({ retention: { gfs: { daily: 0, weekly: 0, monthly: 0, yearly: 0 }, minKeep: 1 } }))).toEqual(['gfs']);
    expect(validateRetentionStep(draft({ retention: { keepLast: 0, minKeep: 0 } }))).toEqual(['keepLast', 'minKeep']);
    expect(validateRetentionStep(draft({ retention: { maxTotalBytes: 0, minKeep: 1 } }))).toEqual(['maxTotal']);
  });
});

describe('options step', () => {
  it('name required and unique per server (case-insensitive), except itself', () => {
    expect(validateOptionsStep(draft({ name: '  ' }), { plans })).toEqual(['nameRequired']);
    expect(validateOptionsStep(draft({ name: 'SHOP (mysql)' }), { plans })).toEqual(['nameTaken']);
    expect(validateOptionsStep(draft({ name: 'shop (MySQL)' }), { plans, planId: 'p1' })).toEqual([]);
    expect(validateOptionsStep(draft({ name: 'shop (MySQL)', serverId: 's2' }), { plans })).toEqual([]);
  });
  it('ranges of compression, timeout and retries', () => {
    expect(
      validateOptionsStep(draft({ options: { method: 'deflate', compressionLevel: 10, timeoutMinutes: 0, retries: 6 } }), { plans }),
    ).toEqual(['compression', 'timeout', 'retries']);
  });
});

describe('summary', () => {
  it('aggregates every step and points to the first invalid one', () => {
    const ctx = { accesses: ['mysql'] as const, plans, now: NOW };
    const bad = draft({ database: null, name: '' });
    expect(stepIssues('summary', bad, { ...ctx, accesses: ['mysql'] })).toEqual(['databaseRequired', 'nameRequired']);
    expect(firstInvalidStep(bad, { ...ctx, accesses: ['mysql'] })).toBe('resource');
    expect(firstInvalidStep(draft(), { ...ctx, accesses: ['mysql'] })).toBeNull();
  });
});

describe('destinations step', () => {
  const MAC = '00000000-0000-7000-8000-000000000001';
  it('Este Mac as the primary is valid by default', () => {
    expect(validateDestinationsStep(draft(), {})).toEqual([]);
  });
  it('exactly one primary, no repeated destination, valid retentions', () => {
    expect(validateDestinationsStep(draft({ targets: [] }), {})).toEqual(['targetsPrimary']);
    expect(
      validateDestinationsStep(
        draft({
          targets: [
            { destinationId: MAC, role: 'primary' },
            { destinationId: MAC, role: 'copy' },
          ],
        }),
        {},
      ),
    ).toEqual(['targetsDuplicate']);
    expect(
      validateDestinationsStep(draft({ targets: [{ destinationId: MAC, role: 'primary' }, { destinationId: 'usb', role: 'copy', retention: { keepLast: 0, minKeep: 0 } }] }), {}),
    ).toContain('targetsRetention');
  });
  it('the removable source volume cannot be one of its destinations', () => {
    const d = draft({
      kind: 'files',
      root: '/Volumes/FOTOS/Fotos',
      volume: { uuid: 'F0705', relativeRoot: 'Fotos', label: 'FOTOS' },
      targets: [{ destinationId: MAC, role: 'primary' }, { destinationId: 'usb', role: 'copy' }],
    });
    expect(validateDestinationsStep(d, { destinationVolumes: { usb: 'F0705' } })).toEqual(['sourceVolumeIsDestination']);
    expect(validateDestinationsStep(d, { destinationVolumes: { usb: 'OTHER' } })).toEqual([]);
  });
  it('«Al conectarlo» needs a removable source', () => {
    const d = draft({ kind: 'files', root: '/srv', schedule: { mode: 'whenConnected', minIntervalHours: 12 } });
    expect(stepIssues('schedule', d, { accesses: ['local'], plans, now: NOW })).toContain('whenConnectedNeedsVolume');
  });
});
