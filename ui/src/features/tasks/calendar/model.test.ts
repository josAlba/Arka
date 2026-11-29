import { describe, expect, it } from 'vitest';
import type { CalendarDto, CalendarPlanDto } from '@/lib/contracts-daily';
import { DAY, HOUR, MINUTE, MIN_BLOCK_PX, PX_PER_HOUR, dropTime, placeRow, rangeOf, rowOverlaps, rowsOf, shift, span, startOfWeek, stretches, subLanes } from './model';

const identity = { hue: 200, source: 'own' as const };

function plan(id: string, serverId: string, extra: Partial<CalendarPlanDto> = {}): CalendarPlanDto {
  return {
    planId: id,
    planName: id,
    serverId,
    serverName: serverId,
    identity,
    enabled: true,
    lane: 'scheduled',
    scheduleLabel: '',
    retime: 'drag',
    averageSecs: 1800,
    estimated: false,
    ...extra,
  };
}

describe('calendar ranges', () => {
  it('weeks start on Monday at local midnight and have 7 days', () => {
    // Thursday 26/11/2026 12:00 local.
    const thursday = new Date(2026, 10, 26, 12).getTime();
    const week = rangeOf('week', thursday);
    expect(new Date(week.from).getDay()).toBe(1);
    expect(new Date(week.from).getHours()).toBe(0);
    expect(week.days).toHaveLength(7);
    expect(week.from).toBe(startOfWeek(thursday));
    const day = rangeOf('day', thursday);
    expect(day.to - day.from).toBeGreaterThanOrEqual(23 * HOUR);
    expect(new Date(shift('week', thursday, 1)).getDate()).toBe(3);
    expect(new Date(shift('day', thursday, -1)).getDate()).toBe(25);
  });

  it('places spans and clips them to the range', () => {
    const from = 0;
    const to = DAY;
    expect(span(HOUR, 2 * HOUR, from, to, 50)).toEqual({ left: 50, width: 50 });
    expect(span(-HOUR, HOUR, from, to, 50)).toEqual({ left: 0, width: 50 });
    expect(span(DAY, DAY + HOUR, from, to, 50)).toBeNull();
    expect(span(HOUR, HOUR + MINUTE, from, to, 50)?.width).toBe(4);
    // A short copy keeps its exact start and grows to the right up to the minimum width.
    expect(span(HOUR, HOUR + MINUTE, from, to, 50, MIN_BLOCK_PX)).toEqual({ left: 50, width: MIN_BLOCK_PX });
  });
});

describe('rows and lanes', () => {
  it('groups by server or by group, with untimed lanes last', () => {
    const plans = [
      plan('a', 'web'),
      plan('b', 'web', { groupId: 'g1', groupName: 'Tienda' }),
      plan('c', 'db', { groupId: 'g1', groupName: 'Tienda' }),
      plan('m', 'db', { lane: 'manual' }),
    ];
    expect(rowsOf(plans, 'server', 'Sin grupo').map((r) => r.key)).toEqual(['db', 'web', 'lane:manual']);
    const byGroup = rowsOf(plans, 'group', 'Sin grupo');
    expect(byGroup.map((r) => r.label)).toEqual(['Tienda', 'Sin grupo', 'manual']);
    expect(byGroup[0]?.plans.map((p) => p.planId)).toEqual(['b', 'c']);
  });

  it('stacks overlapping blocks in sub-lanes and reuses free ones', () => {
    const { lane, count } = subLanes([
      { id: 'x', start: 0, end: 30 },
      { id: 'y', start: 10, end: 40 },
      { id: 'z', start: 30, end: 50 },
      { id: 'w', start: 40, end: 60 },
    ]);
    expect(count).toBe(2);
    expect([lane.get('x'), lane.get('y'), lane.get('z'), lane.get('w')]).toEqual([0, 1, 0, 1]);
    expect(subLanes([]).count).toBe(1);
  });

  it('places the blocks of a row with past ones dimmed', () => {
    const from = new Date(2026, 10, 23).getTime();
    const calendar: CalendarDto = {
      from: new Date(from).toISOString(),
      to: new Date(from + 7 * DAY).toISOString(),
      now: new Date(from + 3 * DAY).toISOString(),
      plans: [plan('a', 'web'), plan('b', 'web')],
      blocks: [
        { planId: 'a', start: new Date(from + DAY).toISOString(), end: new Date(from + DAY + HOUR).toISOString(), kind: 'succeeded' },
        { planId: 'b', start: new Date(from + DAY + 30 * MINUTE).toISOString(), end: new Date(from + DAY + 90 * MINUTE).toISOString(), kind: 'failed' },
        { planId: 'a', start: new Date(from + 4 * DAY).toISOString(), end: new Date(from + 4 * DAY + HOUR).toISOString(), kind: 'scheduled' },
      ],
      overlaps: [
        { kind: 'server', start: new Date(from + 4 * DAY).toISOString(), end: new Date(from + 4 * DAY + HOUR).toISOString(), planIds: ['a', 'b'], serverId: 'web', limit: 1 },
        { kind: 'server', start: new Date(from).toISOString(), end: new Date(from + HOUR).toISOString(), planIds: ['x'], serverId: 'other', limit: 1 },
      ],
      bands: [{ kind: 'verification', start: new Date(from + HOUR).toISOString(), end: new Date(from + 6 * HOUR).toISOString() }],
      maxConcurrentRuns: 4,
    };
    const [row] = rowsOf(calendar.plans, 'server', '');
    if (!row) throw new Error('no row');
    const { blocks, lanes } = placeRow(row, calendar, 'week');
    expect(lanes).toBe(2);
    expect(blocks.map((b) => [b.plan.planId, b.lane, b.past])).toEqual([
      ['a', 0, true],
      ['b', 1, true],
      ['a', 0, false],
    ]);
    expect(blocks[0]?.left).toBe(24 * PX_PER_HOUR.week);
    expect(rowOverlaps(row, calendar.overlaps)).toHaveLength(1);
    expect(stretches(calendar.bands, calendar, 'week')[0]?.width).toBe(5 * PX_PER_HOUR.week);
  });
});

describe('short copies', () => {
  it('get the minimum width and stack when that width makes them touch, never covering each other', () => {
    const from = new Date(2026, 10, 23).getTime();
    const at = (min: number) => new Date(from + DAY + min * MINUTE).toISOString();
    const calendar: CalendarDto = {
      from: new Date(from).toISOString(),
      to: new Date(from + 7 * DAY).toISOString(),
      now: new Date(from).toISOString(),
      plans: [plan('a', 'web'), plan('b', 'web'), plan('c', 'web')],
      blocks: [
        // Two-minute copies 10 and 60 minutes apart: in the week (22 px/h) 10 minutes are ~4 px.
        { planId: 'a', start: at(0), end: at(2), kind: 'scheduled' },
        { planId: 'b', start: at(10), end: at(12), kind: 'scheduled' },
        { planId: 'c', start: at(60), end: at(62), kind: 'scheduled' },
      ],
      overlaps: [],
      bands: [],
      maxConcurrentRuns: 4,
    };
    const [row] = rowsOf(calendar.plans, 'server', '');
    if (!row) throw new Error('no row');
    for (const view of ['week', 'day'] as const) {
      const { blocks, lanes } = placeRow(row, calendar, view);
      for (const b of blocks) {
        expect(b.width).toBeGreaterThanOrEqual(MIN_BLOCK_PX);
        expect(b.left).toBeCloseTo(((Date.parse(b.block.start) - from) / HOUR) * PX_PER_HOUR[view]);
      }
      // No two drawn boxes of one lane overlap.
      for (const x of blocks)
        for (const y of blocks)
          if (x !== y && x.lane === y.lane) expect(x.left + x.width <= y.left || y.left + y.width <= x.left).toBe(true);
      if (view === 'week') {
        expect(lanes).toBe(2);
        expect(blocks.map((b) => b.lane)).toEqual([0, 1, 0]);
      } else {
        // 52 px/h: 10 minutes are ~8.7 px, still touching; an hour apart is free.
        expect(blocks.map((b) => b.lane)).toEqual([0, 1, 0]);
      }
    }
  });
});

describe('dragging', () => {
  it('turns pixels into a time snapped to 5 minutes', () => {
    const start = new Date(2026, 10, 30, 3, 15).getTime();
    // 52 px = 1 h in the day view.
    expect(dropTime(start, 52, 'day') - start).toBe(HOUR);
    expect(dropTime(start, 46, 'day') - start).toBe(HOUR - 5 * MINUTE);
    expect(dropTime(start, -PX_PER_HOUR.week * 24, 'week') - start).toBe(-DAY);
    expect(dropTime(start, 1, 'day')).toBe(start);
  });
});
