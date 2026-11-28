/**
 * Mock of the space watch and the alerts (SDD §10.9, §10.10): the space of every server and of this computer, and
 * the notification centre with a realistic history (open and resolved, read and unread,
 * repeated). A failed run opens an alert and the next correct one resolves it, as the
 * backend's `AlertPolicy` does; a measure that turns `Low`/`Critical` opens a "poco espacio"
 * alert and a system notification that leads to it.
 */
import type {
  AlertDto,
  AlertFilterDto,
  AlertKind,
  AlertPageDto,
  AlertSummaryDto,
  LowSpacePolicyDto,
  Severity,
  SpaceOverviewDto,
  SpacePathDto,
  SpaceSubjectDto,
  SpaceSubjectRef,
} from '../contracts-alerts';
import { DEFAULT_SPACE_POLICY } from '../contracts-alerts';
import type { AppNotificationPayload, RunStateEvent } from '../contracts';
import { freePermille, isAlarm, levelOf, worstPath } from '../space';
import { DAY, HOUR, MINUTE, type MockServer, type MockWorld } from './world';

const GB = 1_000_000_000;
const THIS_MAC = 'this-mac';

/** A measure as the mock keeps it (before the levels are computed). */
interface Measure {
  path: string;
  total?: number;
  free?: number;
  unavailable?: { code: string; message?: string };
}

interface Watch {
  enabled: boolean;
  policy?: LowSpacePolicyDto;
}

export interface LocalVolume {
  path: string;
  total: number;
  free: number;
  mounted: boolean;
}

export class MockAlerts {
  private readonly measures = new Map<string, { paths: Measure[]; at: number }>();
  private readonly watches = new Map<string, Watch>();
  private alerts: AlertDto[] = [];
  private serial = 0;

  constructor(
    private readonly world: MockWorld,
    private readonly invalidate: (keys: string[][]) => void,
    private readonly notify: (n: AppNotificationPayload) => void,
    private readonly local: () => LocalVolume,
    now: number,
    seeded: boolean,
  ) {
    if (seeded) this.seed(now);
  }

  // =========================================================================
  // Space
  // =========================================================================

  private policy(key: string): LowSpacePolicyDto {
    return this.watches.get(key)?.policy ?? this.world.settings.space ?? DEFAULT_SPACE_POLICY;
  }

  /** What each server reaches (the same rules as the backend's `SpaceMeasurer`). */
  private measureServer(server: MockServer): Measure[] {
    const kinds = server.accessConfigs.map((a) => a.kind);
    const roots = this.world.plans
      .filter((p) => p.resource.serverId === server.id && p.source.kind === 'files')
      .map((p) => (p.source.kind === 'files' ? p.source.root : ''));
    const paths = [...new Set([...roots, '~'])];
    if (!kinds.some((k) => k === 'sftp' || k === 'ftp' || k === 'local')) {
      const db = kinds.some((k) => k === 'mysql' || k === 'postgres');
      return [{ path: '~', unavailable: { code: db ? 'databaseOnly' : 'noFileAccess' } }];
    }
    if (!kinds.includes('sftp') && !kinds.includes('local') && kinds.includes('ftp')) {
      return paths.map((path) => ({ path, unavailable: { code: 'ftpNotReported' } }));
    }
    const stored = this.measures.get(server.id)?.paths;
    return paths.map((path) => stored?.find((m) => m.path === path && m.free !== undefined) ?? { path, total: 200 * GB, free: 120 * GB });
  }

  private seed(now: number): void {
    const set = (id: string, paths: Measure[], ago: number) => this.measures.set(id, { paths, at: now - ago });
    set('srv-web-01', [
      { path: '/var/www', total: 80 * GB, free: 2.1 * GB },
      { path: '~', total: 80 * GB, free: 2.1 * GB },
      { path: '/var/lib/mysql', total: 500 * GB, free: 121 * GB },
    ], 4 * MINUTE);
    set('srv-api-02', [{ path: '~', unavailable: { code: 'databaseOnly' } }], 12 * MINUTE);
    set('srv-crm-db', [{ path: '~', unavailable: { code: 'databaseOnly' } }], 3 * DAY);
    set('srv-legacy', [{ path: '/srv/legacy-app', unavailable: { code: 'sftpNotReported' } }, { path: '~', unavailable: { code: 'sftpNotReported' } }], 12 * DAY);
    set('srv-nas-media', [
      { path: '/volume1/media', total: 4_000 * GB, free: 280 * GB },
      { path: '~', total: 4_000 * GB, free: 280 * GB },
    ], 9 * MINUTE);
    // FTP only (the showcase world): the server does not announce AVBL.
    for (const s of this.world.servers) {
      if (!this.measures.has(s.id)) set(s.id, this.measureServer(s), 20 * MINUTE);
    }
    this.seedAlerts(now);
  }

  private server(id: string): MockServer | undefined {
    return this.world.servers.find((s) => s.id === id);
  }

  private subjectDto(kind: SpaceSubjectRef['kind'], id: string, name: string | undefined, measures: Measure[], at: number | undefined): SpaceSubjectDto {
    const watch = this.watches.get(id);
    const effective = this.policy(id);
    const enabled = watch?.enabled ?? true;
    const paths: SpacePathDto[] = enabled
      ? measures.map((m) => {
          const level = m.free === undefined ? 'unknown' : levelOf(effective, m.free, m.total);
          const permille = m.free === undefined ? undefined : freePermille(m.free, m.total);
          return {
            path: m.path,
            level,
            ...(m.total !== undefined ? { total: m.total } : {}),
            ...(m.free !== undefined ? { free: m.free } : {}),
            ...(permille !== undefined ? { freePermille: permille } : {}),
            ...(m.unavailable ? { unavailable: { ...m.unavailable } } : {}),
            ...(at !== undefined && m.free !== undefined ? { measuredAt: new Date(at).toISOString() } : {}),
          };
        })
      : [];
    const worst = worstPath({ paths });
    return {
      kind,
      id,
      ...(name !== undefined ? { name } : {}),
      enabled,
      ...(watch?.policy ? { policy: { ...watch.policy } } : {}),
      effective: { ...effective },
      level: worst?.level ?? 'unknown',
      paths,
      ...(at !== undefined && enabled ? { observedAt: new Date(at).toISOString() } : {}),
    };
  }

  private thisMac(now: number): SpaceSubjectDto {
    const v = this.local();
    const m: Measure = v.mounted ? { path: v.path, total: v.total, free: v.free } : { path: v.path, unavailable: { code: 'disconnected' } };
    return this.subjectDto('thisMac', THIS_MAC, undefined, [m], now - 40_000);
  }

  overview(subject: SpaceSubjectRef | undefined, now: number): SpaceOverviewDto {
    const subjects: SpaceSubjectDto[] = this.world.servers.map((s) => {
      const m = this.measures.get(s.id);
      return this.subjectDto('server', s.id, s.name, m?.paths ?? [], m?.at);
    });
    subjects.push(this.thisMac(now));
    const filtered = subject ? subjects.filter((s) => s.kind === subject.kind && s.id === subject.id) : subjects;
    return structuredClone({ defaults: { ...(this.world.settings.space ?? DEFAULT_SPACE_POLICY) }, subjects: filtered });
  }

  setWatch(subject: SpaceSubjectRef, enabled: boolean, policy: LowSpacePolicyDto | undefined): void {
    if (subject.kind === 'server' && !this.server(subject.id)) throw new Error('not_found');
    if (policy && (policy.criticalPercent > policy.lowPercent || policy.criticalBytes > policy.lowBytes || policy.lowPercent > 100)) throw new Error('invalid_input');
    this.watches.set(subject.id, { enabled, ...(policy ? { policy: { ...policy } } : {}) });
    if (!enabled) this.resolveWhere((a) => a.kind === 'lowSpace' && a.serverId === subject.id, Date.now());
    this.invalidate([['space'], ['activity'], ['alerts']]);
  }

  check(subject: SpaceSubjectRef, now: number): SpaceSubjectDto {
    if (subject.kind === 'thisMac') {
      this.invalidate([['space']]);
      return structuredClone(this.thisMac(now));
    }
    const server = this.server(subject.id);
    if (!server) throw new Error('not_found');
    if (this.watches.get(subject.id)?.enabled === false) throw new Error('invalid_input');
    if (server.health === 'offline') throw new Error('server_offline');
    const before = this.overview({ kind: 'server', id: server.id }, now).subjects[0];
    // A measure moves the free space a little (files come and go).
    const paths = this.measureServer(server).map((m) => (m.free !== undefined && m.total !== undefined ? { ...m, free: Math.max(0, Math.min(m.total, m.free * (0.985 + 0.02 * ((this.serial++ % 5) / 4)))) } : m));
    this.measures.set(server.id, { paths, at: now });
    const after = this.overview({ kind: 'server', id: server.id }, now).subjects[0];
    if (after) this.levelAlerts(server, before, after, now);
    this.invalidate([['space']]);
    if (!after) throw new Error('not_found');
    return structuredClone(after);
  }

  /** Free space where a restore writes: the longest measured prefix of `path`. */
  freeAt(serverId: string | undefined, path: string): { free: number; path: string } | undefined {
    if (!serverId) {
      const v = this.local();
      return v.mounted ? { free: v.free, path: v.path } : undefined;
    }
    if (this.watches.get(serverId)?.enabled === false) return undefined;
    const measured = (this.measures.get(serverId)?.paths ?? []).filter((m) => m.free !== undefined);
    const prefix = measured.filter((m) => m.path !== '~' && (path === m.path || path.startsWith(`${m.path.replace(/\/$/, '')}/`))).sort((a, b) => b.path.length - a.path.length)[0];
    const pick = prefix ?? measured.find((m) => m.path === '~');
    return pick?.free !== undefined ? { free: pick.free, path: pick.path } : undefined;
  }

  // =========================================================================
  // Alerts
  // =========================================================================

  private add(a: Omit<AlertDto, 'id' | 'titleKey'>): AlertDto {
    const alert: AlertDto = { ...a, id: `alert-${++this.serial}-${a.kind}`, titleKey: `alerts.kind.${a.kind}` };
    this.alerts.push(alert);
    return alert;
  }

  /** Opens an alert, or repeats the open one of the same kind and subject. */
  raise(kind: AlertKind, severity: Severity, subjectKind: string, subjectId: string, params: Record<string, string>, extra: Partial<AlertDto>, at: number): AlertDto {
    const iso = new Date(at).toISOString();
    const open = this.alerts.find((a) => a.kind === kind && a.subjectKind === subjectKind && a.subjectId === subjectId && a.state === 'open');
    if (open) {
      Object.assign(open, { severity, params, lastAt: iso, count: open.count + 1, read: false });
      this.invalidate([['alerts']]);
      return open;
    }
    const alert = this.add({ kind, severity, subjectKind, subjectId, params, firstAt: iso, lastAt: iso, count: 1, state: 'open', read: false, ...extra });
    this.invalidate([['alerts']]);
    return alert;
  }

  private resolveWhere(match: (a: AlertDto) => boolean, at: number, by: 'auto' | 'manual' = 'auto'): void {
    let changed = false;
    for (const a of this.alerts) {
      if (a.state === 'open' && match(a)) {
        Object.assign(a, { state: 'resolved', resolvedAt: new Date(at).toISOString(), resolvedBy: by });
        if (by === 'manual') a.read = true;
        changed = true;
      }
    }
    if (changed) this.invalidate([['alerts']]);
  }

  private levelAlerts(server: MockServer, before: SpaceSubjectDto | undefined, after: SpaceSubjectDto, now: number): void {
    for (const p of after.paths) {
      const was = before?.paths.find((b) => b.path === p.path)?.level ?? 'unknown';
      if (isAlarm(p.level) && p.level !== was) {
        const alert = this.raise(
          'lowSpace',
          p.level === 'critical' ? 'critical' : 'warning',
          'space',
          `server:${server.id}:${p.path}`,
          { serverId: server.id, serverName: server.name, path: p.path, level: p.level, ...(p.free !== undefined ? { free: String(Math.round(p.free)) } : {}), ...(p.total !== undefined ? { total: String(p.total) } : {}) },
          { serverId: server.id },
          now,
        );
        this.notify({ kind: 'lowSpace', level: p.level === 'critical' ? 'error' : 'warn', title: `Poco espacio en ${server.name}`, body: `${p.path}`, target: { kind: 'alert', alertId: alert.id } });
      } else if (!isAlarm(p.level) && isAlarm(was) && p.level !== 'unknown') {
        this.resolveWhere((a) => a.kind === 'lowSpace' && a.subjectId === `server:${server.id}:${p.path}`, now);
      }
    }
  }

  /** A run ended: a failure opens (or repeats) its alert, a success resolves it. */
  onRunState(e: RunStateEvent, now: number): void {
    const plan = this.world.plans.find((p) => p.resource.id === e.planId);
    const server = this.server(e.serverId);
    if (e.state === 'failed') {
      this.raise(
        'runFailed',
        'critical',
        'plan',
        e.planId,
        { planName: plan?.name ?? '', serverName: server?.name ?? '', planId: e.planId, serverId: e.serverId, runId: e.runId, message: 'Timeout tras 10 s' },
        { serverId: e.serverId, planId: e.planId },
        now,
      );
    } else if (e.state === 'succeeded') {
      this.resolveWhere((a) => a.kind === 'runFailed' && a.planId === e.planId, now);
    }
  }

  private seedAlerts(now: number): void {
    const iso = (ms: number) => new Date(now - ms).toISOString();
    const name = (id: string) => this.server(id)?.name ?? id;
    const plan = (id: string) => this.world.plans.find((p) => p.resource.id === id)?.name ?? id;
    const has = (id: string) => this.server(id) !== undefined;
    const seed = (a: Omit<AlertDto, 'id' | 'titleKey'>) => this.add(a);
    if (has('srv-crm-db')) {
      seed({ kind: 'serverDown', severity: 'critical', subjectKind: 'server', subjectId: 'srv-crm-db', serverId: 'srv-crm-db', params: { serverName: name('srv-crm-db'), serverId: 'srv-crm-db', since: iso(3 * HOUR) }, firstAt: iso(3 * HOUR - 5 * MINUTE), lastAt: iso(3 * HOUR - 5 * MINUTE), count: 1, state: 'open', read: false });
      seed({ kind: 'runFailed', severity: 'critical', subjectKind: 'plan', subjectId: 'plan-crm', serverId: 'srv-crm-db', planId: 'plan-crm', params: { planName: plan('plan-crm'), serverName: name('srv-crm-db'), planId: 'plan-crm', serverId: 'srv-crm-db', runId: 'run-crm-failed', code: 'Timeout', message: 'Timeout tras 10 s al conectar con 192.168.4.20:3306' }, firstAt: iso(DAY + 2 * HOUR), lastAt: iso(20 * MINUTE), count: 4, state: 'open', read: false });
    }
    if (has('srv-web-01')) {
      seed({ kind: 'lowSpace', severity: 'critical', subjectKind: 'space', subjectId: 'server:srv-web-01:/var/www', serverId: 'srv-web-01', params: { serverName: name('srv-web-01'), serverId: 'srv-web-01', path: '/var/www', level: 'critical', free: String(2.1 * GB), total: String(80 * GB) }, firstAt: iso(35 * MINUTE), lastAt: iso(35 * MINUTE), count: 1, state: 'open', read: false });
      seed({ kind: 'versionDamaged', severity: 'critical', subjectKind: 'version', subjectId: 'ver-shop-old', planId: 'plan-shop', params: { planName: plan('plan-shop'), planId: 'plan-shop', versionId: 'ver-shop-old', state: 'corrupt' }, firstAt: iso(DAY + 5 * HOUR), lastAt: iso(DAY + 5 * HOUR), count: 1, state: 'resolved', resolvedAt: iso(DAY + 2 * HOUR), resolvedBy: 'manual', read: true });
    }
    if (has('srv-nas-media')) {
      seed({ kind: 'lowSpace', severity: 'warning', subjectKind: 'space', subjectId: 'server:srv-nas-media:/volume1/media', serverId: 'srv-nas-media', params: { serverName: name('srv-nas-media'), serverId: 'srv-nas-media', path: '/volume1/media', level: 'low', free: String(280 * GB), total: String(4_000 * GB) }, firstAt: iso(2 * DAY), lastAt: iso(2 * DAY), count: 1, state: 'open', read: true });
      seed({ kind: 'retentionQuota', severity: 'warning', subjectKind: 'plan', subjectId: 'plan-media', serverId: 'srv-nas-media', planId: 'plan-media', params: { planName: plan('plan-media'), serverName: name('srv-nas-media'), planId: 'plan-media', serverId: 'srv-nas-media', kept: String(212 * GB), limit: String(200 * GB) }, firstAt: iso(6 * DAY), lastAt: iso(DAY + 9 * HOUR), count: 3, state: 'open', read: true });
    }
    if (has('srv-legacy')) {
      seed({ kind: 'hostKeyChanged', severity: 'critical', subjectKind: 'server', subjectId: 'srv-legacy', serverId: 'srv-legacy', params: { serverName: name('srv-legacy'), serverId: 'srv-legacy', runId: 'run-legacy', message: 'La huella SSH ya no coincide' }, firstAt: iso(4 * DAY), lastAt: iso(4 * DAY), count: 1, state: 'open', read: true });
    }
    if (has('srv-api-02')) {
      seed({ kind: 'containerProblem', severity: 'warning', subjectKind: 'container', subjectId: 'srv-api-02/shop-api', serverId: 'srv-api-02', params: { serverName: name('srv-api-02'), serverId: 'srv-api-02', name: 'shop-api', problem: 'restartLoop', restarts: '4' }, firstAt: iso(5 * HOUR), lastAt: iso(4 * HOUR), count: 2, state: 'resolved', resolvedAt: iso(2 * HOUR), resolvedBy: 'auto', read: false });
      seed({ kind: 'restoreFailed', severity: 'warning', subjectKind: 'restore', subjectId: 'restore-partial', params: { restoreId: 'restore-partial', partial: 'true', succeeded: '1', failed: '1' }, firstAt: iso(5 * DAY), lastAt: iso(5 * DAY), count: 1, state: 'resolved', resolvedAt: iso(4 * DAY), resolvedBy: 'manual', read: true });
    }
  }

  private matches(a: AlertDto, f: AlertFilterDto): boolean {
    if (f.openOnly && a.state !== 'open') return false;
    if (f.unreadOnly && a.read) return false;
    if (f.kinds?.length && !f.kinds.includes(a.kind)) return false;
    if (f.severities?.length && !f.severities.includes(a.severity)) return false;
    if (f.serverId && a.serverId !== f.serverId) return false;
    if (f.planId && a.planId !== f.planId) return false;
    if (f.groupId) {
      const group = a.serverId ? this.server(a.serverId)?.groupId : undefined;
      if (f.groupId === 'ungrouped' ? group !== undefined || !a.serverId : group !== f.groupId) return false;
    }
    const q = f.search?.trim().toLowerCase();
    if (q && !Object.entries(a.params).some(([k, v]) => !k.endsWith('Id') && v.toLowerCase().includes(q))) return false;
    return true;
  }

  list(filter: AlertFilterDto, page: { page: number; pageSize: number }): AlertPageDto {
    const all = this.alerts.filter((a) => this.matches(a, filter)).sort((a, b) => b.lastAt.localeCompare(a.lastAt) || b.id.localeCompare(a.id));
    const start = page.page * page.pageSize;
    return structuredClone({ items: all.slice(start, start + page.pageSize), total: all.length });
  }

  summary(): AlertSummaryDto {
    const unread = this.alerts.filter((a) => !a.read);
    const open = this.alerts.filter((a) => a.state === 'open');
    return {
      unread: unread.length,
      unreadCritical: unread.filter((a) => a.severity === 'critical').length,
      open: open.length,
      openCritical: open.filter((a) => a.severity === 'critical').length,
      openWarning: open.filter((a) => a.severity === 'warning').length,
    };
  }

  markRead(ids: string[] | undefined): number {
    let n = 0;
    for (const a of this.alerts) {
      if (!a.read && (!ids || ids.includes(a.id))) {
        a.read = true;
        n += 1;
      }
    }
    if (ids?.some((id) => !this.alerts.some((a) => a.id === id))) throw new Error('not_found');
    if (n > 0) this.invalidate([['alerts']]);
    return n;
  }

  resolve(id: string, now: number): void {
    const a = this.alerts.find((x) => x.id === id);
    if (!a) throw new Error('not_found');
    if (a.state !== 'open') throw new Error('invalid_input');
    this.resolveWhere((x) => x.id === id, now, 'manual');
  }

  clearResolved(): number {
    const before = this.alerts.length;
    this.alerts = this.alerts.filter((a) => a.state === 'open');
    const n = before - this.alerts.length;
    if (n > 0) this.invalidate([['alerts']]);
    return n;
  }

  /** Test seam: an empty centre ("Todo en orden"). */
  clearAll(): void {
    this.alerts = [];
    this.invalidate([['alerts']]);
  }
}
