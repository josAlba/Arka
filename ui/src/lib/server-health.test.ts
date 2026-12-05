import { beforeEach, describe, expect, it } from 'vitest';
import type { ServerNodeDto } from './contracts';
import { useServerHealth, withLiveHealth, type HealthEvent } from './server-health';

const event = (over: Partial<HealthEvent> = {}): HealthEvent => ({
  serverId: 'srv-1',
  health: 'online',
  latencyMs: 12,
  ...over,
});

describe('live server health', () => {
  beforeEach(() => {
    useServerHealth.setState({ byServer: {} });
  });

  it('does not notify a repeated probe with the same values', () => {
    useServerHealth.getState().apply(event());
    const first = useServerHealth.getState().byServer['srv-1'];
    useServerHealth.getState().apply(event());
    expect(useServerHealth.getState().byServer['srv-1']).toBe(first);
  });

  it('updates when the health really changes', () => {
    useServerHealth.getState().apply(event());
    useServerHealth.getState().apply(event({ health: 'offline', offlineSince: '2026-12-05T10:00:00Z' }));
    const live = useServerHealth.getState().byServer['srv-1'];
    expect(live?.health).toBe('offline');
    expect(live?.offlineSince).toBe('2026-12-05T10:00:00Z');
  });
});

describe('withLiveHealth', () => {
  it('overlays the live values on the read model node', () => {
    const node: ServerNodeDto = {
      id: 'srv-1',
      name: 'web-01',
      host: '10.0.0.1',
      health: 'unknown',
      accesses: [],
      identity: { hue: 120, source: 'accent' },
    };
    expect(withLiveHealth(node, undefined)).toBe(node);
    const merged = withLiveHealth(node, { health: 'online', latencyMs: 7, checkedAt: 1 });
    expect(merged.health).toBe('online');
    expect(merged.latencyMs).toBe(7);
    expect(node.health).toBe('unknown');
  });
});
