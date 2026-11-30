import { describe, expect, it } from 'vitest';
import type { PlanDefinitionDto, PlanSummaryDto, ResourceNodeDto, RetentionInput, SourceInput } from '@/bindings';
import type { BackupOptionsDto, PlanUpdateDto, RetentionPolicyDto, ScheduleDto, SourceDto } from '@/lib/contracts';
import {
  createPlanToBackend,
  optionsFromBackend,
  optionsToBackend,
  planEditToBackend,
  planFromBackend,
  retentionFromBackend,
  retentionToBackend,
  sameRetention,
  sameTargets,
  scheduleFromBackend,
  scheduleToBackend,
  sourceFromBackend,
  sourceToBackend,
  targetsFromBackend,
  targetsToBackend,
} from './plans';

describe('schedule', () => {
  const cases: [ScheduleDto, ReturnType<typeof scheduleToBackend>][] = [
    [{ kind: 'manual' }, { type: 'manual' }],
    [{ kind: 'cron', expression: '15 3 * * 1,3,5' }, { type: 'cron', expr: '15 3 * * 1,3,5' }],
    [{ kind: 'interval', everyMinutes: 360 }, { type: 'interval', everySecs: 21_600 }],
  ];
  it.each(cases)('round-trips %j', (ui, backend) => {
    expect(scheduleToBackend(ui)).toEqual(backend);
    expect(scheduleFromBackend(backend)).toEqual(ui);
  });
  it('trims cron expressions and rounds odd intervals to whole minutes', () => {
    expect(scheduleToBackend({ kind: 'cron', expression: ' 0 3 * * * ' })).toEqual({ type: 'cron', expr: '0 3 * * *' });
    expect(scheduleFromBackend({ type: 'interval', everySecs: 90 })).toEqual({ kind: 'interval', everyMinutes: 2 });
    expect(scheduleFromBackend({ type: 'interval', everySecs: 1 })).toEqual({ kind: 'interval', everyMinutes: 1 });
  });
});

describe('retention', () => {
  it('round-trips every rule', () => {
    const policy: RetentionPolicyDto = {
      keepLast: 7,
      keepWithinDays: 30,
      gfs: { daily: 7, weekly: 4, monthly: 12, yearly: 2 },
      maxTotalBytes: 5e9,
      minKeep: 2,
    };
    expect(retentionFromBackend(retentionToBackend(policy))).toEqual(policy);
  });
  it('turns nulls into absent rules and defaults minKeep to 1', () => {
    const input: RetentionInput = { keepLast: 3, keepWithinDays: null, gfs: null, maxTotalBytes: null, minKeep: null };
    expect(retentionFromBackend(input)).toEqual({ keepLast: 3, minKeep: 1 });
    expect(retentionFromBackend({})).toEqual({ minKeep: 1 });
  });
  it('sends absent rules as null', () => {
    expect(retentionToBackend({ minKeep: 1 })).toEqual({ keepLast: null, keepWithinDays: null, gfs: null, maxTotalBytes: null, minKeep: 1 });
  });
  it('compares policies by value', () => {
    expect(sameRetention({ keepLast: 7, minKeep: 1 }, retentionFromBackend({ keepLast: 7, gfs: null, minKeep: 1 }))).toBe(true);
    expect(sameRetention({ keepLast: 7, minKeep: 1 }, { keepLast: 8, minKeep: 1 })).toBe(false);
  });
});

describe('source', () => {
  it('maps "every table" to tables: null and back', () => {
    const ui: SourceDto = { kind: 'database', access: 'mysql', database: 'shop', selection: { all: true, tables: [], structureOnly: ['logs'] } };
    const backend = sourceToBackend(ui);
    expect(backend).toEqual({ kind: 'database', access: 'mysql', database: 'shop', tables: null, excludeData: ['logs'] });
    expect(sourceFromBackend(backend)).toEqual(ui);
  });
  it('maps a table list', () => {
    const ui: SourceDto = { kind: 'database', access: 'mysql', database: 'shop', selection: { all: false, tables: ['a', 'b'], structureOnly: [] } };
    expect(sourceFromBackend(sourceToBackend(ui))).toEqual(ui);
  });
  it('fills omitted fields of a files source', () => {
    const backend: SourceInput = { kind: 'files', access: 'sftp', root: '/var/www' };
    expect(sourceFromBackend(backend)).toEqual({
      kind: 'files',
      access: 'sftp',
      root: '/var/www',
      include: [],
      exclude: [],
      followSymlinks: false,
      preserveMetadata: false,
      respectArkaignore: true,
      respectGitignore: false,
    });
    const ui: SourceDto = {
      kind: 'files',
      access: 'local',
      root: '/Users/a/site',
      include: ['**/*'],
      exclude: ['*.tmp'],
      followSymlinks: true,
      preserveMetadata: true,
      respectArkaignore: false,
      respectGitignore: true,
    };
    expect(sourceFromBackend(sourceToBackend(ui))).toEqual(ui);
  });
  it('treats database "tables" absent as every table', () => {
    expect(sourceFromBackend({ kind: 'database', access: 'mysql', database: 'crm' })).toMatchObject({ selection: { all: true, tables: [], structureOnly: [] } });
  });
});

describe('options', () => {
  it('round-trips the form options', () => {
    const ui: BackupOptionsDto = { method: 'zstd', compressionLevel: 9, timeoutMinutes: 90, retries: 3 };
    expect(optionsFromBackend(optionsToBackend(ui))).toEqual(ui);
    expect(optionsToBackend(ui)).toEqual({ compression: 'zstd', level: 9, connectTimeoutSecs: null, runTimeoutSecs: 5_400, maxRetries: 3 });
  });
  it('uses the backend defaults for missing values (no run timeout = 24 h)', () => {
    expect(optionsFromBackend({})).toEqual({ method: 'deflate', compressionLevel: 6, timeoutMinutes: 1_440, retries: 2 });
  });
  it('round-trips the backup mode (ADR-013); without one, the backend keeps the stored mode', () => {
    const dedup: BackupOptionsDto = { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2, format: 'dedup', fullReadEveryDays: 14 };
    expect(optionsToBackend(dedup)).toMatchObject({ format: 'dedup', fullReadEveryDays: 14 });
    expect(optionsFromBackend(optionsToBackend(dedup))).toEqual(dedup);
    // A zip never sends the full read (the backend rejects it).
    expect(optionsToBackend({ ...dedup, format: 'zip' })).not.toHaveProperty('fullReadEveryDays');
    expect(optionsToBackend({ method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 })).not.toHaveProperty('format');
  });
  it('keeps the stored connect timeout when editing', () => {
    expect(optionsToBackend({ method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 }, { connectTimeoutSecs: 25 }).connectTimeoutSecs).toBe(25);
  });
});

const definition: PlanDefinitionDto = {
  id: 'p1',
  name: 'shop',
  serverId: 's1',
  source: { kind: 'database', access: 'mysql', database: 'shop', tables: null, excludeData: [] },
  schedule: { type: 'cron', expr: '15 3 * * *' },
  targets: [],
  misfire: 'runOnce',
  retention: { keepLast: 7, keepWithinDays: null, gfs: null, maxTotalBytes: null, minKeep: 1 },
  options: { compression: 'deflate', level: 6, connectTimeoutSecs: 10, runTimeoutSecs: 3_600, maxRetries: 2 },
  enabled: true,
  repoSubdir: 'web-01/db-shop',
};

describe('plans', () => {
  it('joins summary, definition and resource into a PlanDto without nulls', () => {
    const summary: PlanSummaryDto = {
      id: 'p1',
      name: 'shop',
      serverId: 's1',
      serverName: 'web-01',
      serverIdentity: { color: null, hue: 255, source: 'group', icon: { kind: 'library', key: 'store' } },
      kind: 'database',
      access: 'mysql',
      title: 'shop',
      scheduleLabel: 'Cada día a las 03:15',
      retentionLabel: 'Últimas 7 copias',
      enabled: true,
      lineState: 'healthy',
      lastRun: { at: '2026-11-26T03:15:00Z', outcome: 'succeeded', durationMs: 1200, error: null },
      nextRunAt: '2026-11-27T03:15:00Z',
      versionsKept: 3,
      storedBytes: 1000,
      activeRunId: null,
    };
    const resource = { id: 'p1', sizeBytes: 5000, itemCount: 12, versionsMax: 7 } as ResourceNodeDto;
    const plan = planFromBackend(summary, definition, resource);
    expect(plan).toEqual({
      id: 'p1',
      name: 'shop',
      serverId: 's1',
      serverIdentity: { hue: 255, source: 'group', icon: { kind: 'library', key: 'store' } },
      serverName: 'web-01',
      source: { kind: 'database', access: 'mysql', database: 'shop', selection: { all: true, tables: [], structureOnly: [] } },
      schedule: { kind: 'cron', expression: '15 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: true,
      lineState: 'healthy',
      lastRun: { at: '2026-11-26T03:15:00Z', outcome: 'succeeded', durationMs: 1200 },
      nextRunAt: '2026-11-27T03:15:00Z',
      sizeBytes: 5000,
      itemCount: 12,
      versionsKept: 3,
      versionsMax: 7,
      storedBytes: 1000,
    });
    expect('activeRunId' in plan).toBe(false);
    expect(planFromBackend(summary, definition)).not.toHaveProperty('sizeBytes');
  });

  it('builds CreatePlan from the wizard input', () => {
    const out = createPlanToBackend({
      name: '  shop ',
      serverId: 's1',
      source: { kind: 'database', access: 'mysql', database: 'shop', selection: { all: true, tables: [], structureOnly: [] } },
      schedule: { kind: 'manual' },
      retention: { keepLast: 3, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: false,
    });
    expect(out).toMatchObject({ serverId: 's1', name: 'shop', schedule: { type: 'manual' }, misfire: null, retention: { keepLast: 3, minKeep: 1 } });
    expect(out.options).toEqual({ compression: 'deflate', level: 6, connectTimeoutSecs: null, runTimeoutSecs: 3_600, maxRetries: 2 });
  });

  describe('edit diff', () => {
    const same: PlanUpdateDto = {
      name: 'shop',
      schedule: { kind: 'cron', expression: '15 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
      enabled: true,
    };
    it('sends nothing when nothing changed', () => {
      expect(planEditToBackend(definition, same)).toEqual({ update: null, retention: null, enabled: null });
    });
    it('sends only the changed fields', () => {
      const edit = planEditToBackend(definition, { ...same, name: 'shop-db', schedule: { kind: 'interval', everyMinutes: 60 } });
      expect(edit.update).toEqual({ planId: 'p1', name: 'shop-db', schedule: { type: 'interval', everySecs: 3_600 } });
      expect(edit.retention).toBeNull();
      expect(edit.enabled).toBeNull();
    });
    it('changes options keeping the connect timeout', () => {
      const edit = planEditToBackend(definition, { ...same, options: { ...same.options, retries: 4 } });
      expect(edit.update).toEqual({
        planId: 'p1',
        options: { compression: 'deflate', level: 6, connectTimeoutSecs: 10, runTimeoutSecs: 3_600, maxRetries: 4 },
      });
    });
    it('keeps "no run timeout" when another option changes', () => {
      const unlimited = { ...definition, options: { ...definition.options, runTimeoutSecs: null } };
      // The form shows "no limit" as its maximum (24 h); changing the level must not impose it.
      const form = { ...same, options: { ...optionsFromBackend(unlimited.options), compressionLevel: 9 } };
      expect(planEditToBackend(unlimited, form).update?.options?.runTimeoutSecs).toBeNull();
    });
    it('changes retention and the enabled state through their own commands', () => {
      const edit = planEditToBackend(definition, { ...same, retention: { keepWithinDays: 30, minKeep: 2 }, enabled: false });
      expect(edit.update).toBeNull();
      expect(edit.retention).toEqual({ keepLast: null, keepWithinDays: 30, gfs: null, maxTotalBytes: null, minKeep: 2 });
      expect(edit.enabled).toBe(false);
    });
    it('sends the whole source of a files task when its selection changes, keeping the rest', () => {
      const files: PlanDefinitionDto = {
        ...definition,
        source: {
          kind: 'files',
          access: 'local',
          root: '/Volumes/FOTOS/2026',
          include: [],
          exclude: ['*.tmp'],
          followSymlinks: true,
          preserveMetadata: true,
          volume: { uuid: 'U-1', relativeRoot: '2026', label: 'FOTOS' },
          respectArkaignore: true,
          respectGitignore: false,
        },
      };
      const selection = { include: [], exclude: ['*.tmp'], respectArkaignore: true, respectGitignore: false };
      expect(planEditToBackend(files, { ...same, fileSelection: selection }).update).toBeNull();
      const edit = planEditToBackend(files, { ...same, fileSelection: { ...selection, exclude: ['*.tmp', 'cache/', ' '], respectGitignore: true } });
      expect(edit.update).toEqual({
        planId: 'p1',
        source: {
          kind: 'files',
          access: 'local',
          root: '/Volumes/FOTOS/2026',
          include: [],
          exclude: ['*.tmp', 'cache/'],
          followSymlinks: true,
          preserveMetadata: true,
          volume: { uuid: 'U-1', relativeRoot: '2026', label: 'FOTOS' },
          respectArkaignore: true,
          respectGitignore: true,
        },
      });
      // A database task ignores a selection.
      expect(planEditToBackend(definition, { ...same, fileSelection: selection }).update).toBeNull();
    });
  });
});

describe('destinations of a task', () => {
  it('round-trips targets and compares them', () => {
    const targets = [
      { destinationId: 'mac', role: 'primary' as const },
      { destinationId: 'usb', role: 'copy' as const, retention: { keepLast: 4, minKeep: 1 } },
    ];
    const back = targetsFromBackend(targetsToBackend(targets));
    expect(sameTargets(back, targets)).toBe(true);
    expect(sameTargets(back, targets.slice(0, 1))).toBe(false);
    expect(targetsFromBackend(null)).toEqual([]);
  });

  it('«Al conectarlo» keeps its minimum interval in hours', () => {
    const s = { kind: 'whenConnected' as const, minIntervalHours: 12 };
    expect(scheduleFromBackend(scheduleToBackend(s))).toEqual(s);
  });
});
