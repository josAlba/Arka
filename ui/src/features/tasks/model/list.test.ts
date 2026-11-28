import { describe, expect, it } from 'vitest';
import type { LineState, PlanDto, ServerGroupDto } from '@/lib/contracts';
import { countByState, filterPlans, groupPlans, matchesStateFilter } from './list';

function plan(id: string, name: string, serverId: string, lineState: PlanDto['lineState']): PlanDto {
  return {
    id,
    name,
    serverId,
    serverName: serverId === 's1' ? 'web-01' : 'nas',
    source: { kind: 'database', access: 'mysql', database: name, selection: { all: true, tables: [], structureOnly: [] } },
    schedule: { kind: 'manual' },
    retention: { minKeep: 1 },
    options: { method: 'deflate', compressionLevel: 6, timeoutMinutes: 60, retries: 2 },
    enabled: lineState !== 'disabled',
    createdAt: '2026-01-01T00:00:00Z',
    lineState,
    versionsKept: 0,
    storedBytes: 0,
  };
}

const plans = [plan('1', 'tienda', 's1', 'healthy'), plan('2', 'crm', 's2', 'error'), plan('3', 'blog', 's1', 'healthy')];

describe('tasks list', () => {
  it('searches name, server and source (accent-insensitive)', () => {
    expect(filterPlans(plans, 'TIÉNDA', null).map((p) => p.id)).toEqual(['1']);
    expect(filterPlans(plans, 'nas', null).map((p) => p.id)).toEqual(['2']);
    expect(filterPlans(plans, '', 's1').map((p) => p.id)).toEqual(['1', '3']);
  });
  it('counts by state, most urgent first', () => {
    expect(countByState(plans)).toEqual([
      { state: 'error', count: 1 },
      { state: 'healthy', count: 2 },
    ]);
  });
});

describe('groupPlans', () => {
  it('splits the tasks by group in their order, "Sin grupo" last and empty sections out', () => {
    const mk = (id: string, groupId?: string) => ({ id, ...(groupId ? { groupId } : {}) }) as unknown as PlanDto; // only the fields groupPlans reads
    const group = (id: string, position: number) => ({ id, position }) as unknown as ServerGroupDto; // idem
    const sections = groupPlans([mk('a', 'g2'), mk('b'), mk('c', 'g1'), mk('d', 'gone')], [group('g2', 1), group('g1', 0), group('g3', 2)]);
    expect(sections.map((s) => [s.key, s.plans.map((p) => p.id)])).toEqual([
      ['g1', ['c']],
      ['g2', ['a']],
      ['ungrouped', ['b', 'd']],
    ]);
  });
});

describe('matchesStateFilter (the KPIs of the schematic)', () => {
  it('groups the line states like the KPIs count them', () => {
    const p = (lineState: LineState, enabled = true) => ({ lineState, enabled });
    expect(matchesStateFilter(p('offline'), 'errors')).toBe(true);
    expect(matchesStateFilter(p('error'), 'errors')).toBe(true);
    expect(matchesStateFilter(p('warning'), 'errors')).toBe(false);
    expect(matchesStateFilter(p('pending'), 'upToDate')).toBe(true);
    expect(matchesStateFilter(p('healthy', false), 'upToDate')).toBe(false);
    expect(matchesStateFilter(p('copying'), 'copying')).toBe(true);
    expect(matchesStateFilter(p('disabled'), null)).toBe(true);
  });
});
