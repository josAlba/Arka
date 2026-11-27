import { describe, expect, it } from 'vitest';
import { EMPTY_FILTERS } from '../store';
import { NO_SERVER, activeFilterCount, levelSelection, rangeOf, toActivityFilter, toOutcomeFilter, toVersionFilter, toggle } from './filters';

const NOW = new Date(2026, 10, 26, 15).getTime();

describe('registro filters → DTO', () => {
  it('sends nothing for an empty state', () => {
    expect(toVersionFilter(EMPTY_FILTERS)).toEqual({});
    expect(toActivityFilter(EMPTY_FILTERS)).toEqual({});
  });

  it('keeps the chips that apply to each tab', () => {
    const f = {
      ...EMPTY_FILTERS,
      serverIds: ['srv-web-01'],
      planIds: ['plan-shop'],
      kinds: ['database' as const],
      statuses: ['deleted' as const, 'pinned' as const],
      categories: ['retention' as const],
      levels: ['error' as const],
      search: '  orders  ',
    };
    expect(toVersionFilter(f)).toEqual({
      serverIds: ['srv-web-01'],
      planIds: ['plan-shop'],
      kinds: ['database'],
      statuses: ['deleted', 'pinned'],
      search: 'orders',
    });
    expect(toActivityFilter(f)).toEqual({
      serverIds: ['srv-web-01'],
      planIds: ['plan-shop'],
      categories: ['retention'],
      levels: ['error'],
      search: 'orders',
    });
  });

  it('turns a heatmap day into a local [from, to) range', () => {
    const day = new Date(2026, 10, 3, 18).getTime();
    const range = rangeOf('day', NOW, day);
    expect(new Date(range.from).getDate()).toBe(3);
    expect(new Date(range.from).getHours()).toBe(0);
    expect(Date.parse(range.to) - Date.parse(range.from)).toBeGreaterThanOrEqual(23 * 3_600_000);
    expect(toVersionFilter({ ...EMPTY_FILTERS, range })).toEqual({ from: range.from, to: range.to });
  });

  it('quick ranges end tonight', () => {
    const week = rangeOf('7d', NOW);
    expect(new Date(week.from).getDate()).toBe(20);
    expect(new Date(week.to).getDate()).toBe(27);
    expect(rangeOf('today', NOW).from).toBe(new Date(2026, 10, 26).toISOString());
  });

  it('the heatmap follows server/task chips but not the date', () => {
    const f = { ...EMPTY_FILTERS, planIds: ['p'], range: rangeOf('today', NOW) };
    expect(toOutcomeFilter(f, 0)).toEqual({ from: new Date(0).toISOString(), planIds: ['p'] });
  });

  it('counts active filters per tab and toggles chip values', () => {
    const f = { ...EMPTY_FILTERS, kinds: ['files' as const], levels: ['warn' as const], search: 'x' };
    expect(activeFilterCount(f, 'versions')).toBe(2);
    expect(activeFilterCount(f, 'activity')).toBe(2);
    expect(toggle(['a', 'b'], 'a')).toEqual(['b']);
    expect(toggle(['a'], 'b')).toEqual(['a', 'b']);
  });

  it('the level chip selects a level and every higher one (minimum level)', () => {
    expect(levelSelection([], ['warn'])).toEqual(['warn', 'error']);
    expect(levelSelection([], ['info'])).toEqual(['info', 'warn', 'error']);
    expect(levelSelection(['warn', 'error'], ['warn'])).toEqual(['error']);
    expect(levelSelection(['warn', 'error'], ['info', 'warn', 'error'])).toEqual(['info', 'warn', 'error']);
    expect(levelSelection(['warn', 'error'], ['error'])).toEqual([]);
    expect(levelSelection(['error'], [])).toEqual([]);
    expect(levelSelection(['error'], ['error'])).toEqual(['error']);
  });
});

describe('group filter', () => {
  it('passes the groups to versions and activity, and their servers to the heatmap', () => {
    const f = { ...EMPTY_FILTERS, groupIds: ['g1', 'ungrouped'] };
    expect(toVersionFilter(f)).toEqual({ groupIds: ['g1', 'ungrouped'] });
    expect(toActivityFilter(f)).toEqual({ groupIds: ['g1', 'ungrouped'] });
    expect(toOutcomeFilter(f, 0, ['s1', 's2'])).toEqual({ from: new Date(0).toISOString(), serverIds: ['s1', 's2'] });
    expect(toOutcomeFilter({ ...f, serverIds: ['s2', 's9'] }, 0, ['s1', 's2']).serverIds).toEqual(['s2']);
    expect(toOutcomeFilter(f, 0, []).serverIds).toEqual([NO_SERVER]);
    expect(activeFilterCount(f, 'versions')).toBe(2);
  });
});
