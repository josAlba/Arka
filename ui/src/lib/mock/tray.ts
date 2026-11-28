/**
 * The quick panel of the menu bar in the browser (SDD §14.15): `GetTrayStatus` summarised
 * from the engine (tasks, copies, next ones, free space), the restores and the notification
 * centre, and the pause of the engine.
 */
import type { IdentityDto } from '../contracts';
import type { TrayStatusDto } from '../contracts-tray';
import type { MockAlerts } from './alerts';
import type { MockEngine } from './engine';
import type { MockRestores } from './restore';

const ACCENT: IdentityDto = { hue: 163, source: 'accent' };

export class MockTray {
  /** The window actions of the panel, for the tests (`openMainWindow` targets). */
  readonly opened: unknown[] = [];

  constructor(
    private readonly engine: MockEngine,
    private readonly restores: MockRestores,
    private readonly alerts: MockAlerts,
  ) {}

  status(now: number): TrayStatusDto {
    const plans = this.engine.listPlans(now);
    const schematic = this.engine.schematic(now);
    const restoring = this.restores.active(now);
    const count = (state: string) => plans.filter((p) => p.lineState === state).length;
    const runs = plans
      .filter((p) => p.activeRunId !== undefined)
      .map((p) => ({
        runId: p.activeRunId ?? '',
        planId: p.id,
        planName: p.name,
        serverId: p.serverId,
        serverName: p.serverName,
        kind: p.source.kind === 'database' ? ('database' as const) : ('files' as const),
        identity: p.serverIdentity ?? ACCENT,
      }))
      .sort((a, b) => a.runId.localeCompare(b.runId));
    const nextRuns = plans
      .filter((p) => p.enabled && p.nextRunAt !== undefined)
      .sort((a, b) => (a.nextRunAt ?? '').localeCompare(b.nextRunAt ?? '') || a.id.localeCompare(b.id))
      .slice(0, 3)
      .map((p) => ({ planId: p.id, planName: p.name, serverName: p.serverName, at: p.nextRunAt ?? '', identity: p.serverIdentity ?? ACCENT }));
    const pause = this.engine.schedulePause;
    const paused = pause !== null && (pause.until === undefined || now < pause.until);
    return structuredClone({
      plans: {
        total: plans.length,
        enabled: plans.filter((p) => p.enabled).length,
        busy: count('copying') + count('restoring'),
        failed: count('error'),
        warnings: count('warning'),
        offline: count('offline'),
      },
      runs,
      restores: restoring.map((r) => ({ restoreId: r.id, serverNames: r.servers.map((s) => s.name), items: r.items })),
      alerts: this.alerts.summary(),
      latestAlerts: this.alerts.list({ openOnly: true }, { page: 0, pageSize: 3 }).items,
      nextRuns,
      ...(paused && pause
        ? { pause: { since: new Date(pause.since).toISOString(), ...(pause.until !== undefined ? { until: new Date(pause.until).toISOString() } : {}) } }
        : {}),
      disk: { mounted: schematic.localNode.mounted, freeBytes: schematic.localNode.freeBytes, totalBytes: schematic.localNode.totalBytes },
    });
  }
}
