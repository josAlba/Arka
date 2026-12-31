/**
 * The daily operations in the browser (SDD §10.12–§10.14): settings with what this "computer" can do, a
 * report summarised from the engine, the calendar of the mock tasks (with overlaps and the
 * pause / verification bands), the scripts "Probar", the run conditions (`?battery=1`
 * simulates a laptop on battery: copies wait and "Copiar ahora" asks) and `~/.ssh/config`.
 */
import { platformWording } from '@/lib/platform';
import type { PlanDto } from '../contracts';
import type {
  CalendarBandDto,
  CalendarBlockDto,
  CalendarDto,
  CalendarOverlapDto,
  CalendarPlanDto,
  DailySettingsDto,
  DeferredRunDto,
  HookTestDto,
  ReportPeriod,
  RetimePreviewDto,
  RetimeRequest,
  RunConditionsCheckDto,
  SshImportItem,
  SshImportPreviewDto,
  SshImportResultDto,
  TestHookRequest,
  UpdateDailySettingsInput,
  WeeklyReportDto,
} from '../contracts-daily';
import { firesBetween, nextFires } from '../schedule';
import { THIS_MAC_DESTINATION } from '../contracts-destinations';
import type { MockEngine } from './engine';

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const VARIABLES = ['plan', 'server', 'run_id', 'outcome'];
const SECRET = /(pass(word)?|pwd|secret|token|api[-_]?key)=.+|^-p\S*\d|:\/\/[^/@:]+:[^/@]+@/i;

/** Rejects with the UI error code (`lib/errors.ts`), as the Tauri backend does. */
export class MockDailyError extends Error {
  constructor(code: string, field?: string) {
    super(field?.startsWith('hook_') ? (field === 'hook_secret' || field === 'hook_access' ? field : 'invalid_hook') : field?.startsWith('email') && code !== 'not_found' ? 'invalid_input' : code);
  }
}

/** Deterministic pseudo-outcome of a past run. */
function outcomeOf(planId: string, at: number): CalendarBlockDto['kind'] {
  let h = 0;
  for (const c of `${planId}${Math.floor(at / HOUR)}`) h = (h * 31 + c.charCodeAt(0)) | 0;
  const r = Math.abs(h) % 20;
  return r === 0 ? 'failed' : r === 1 ? 'warning' : 'succeeded';
}

/** Sweep: stretches where more than `limit` intervals overlap. */
export function overLimit(items: { start: number; end: number; planId: string }[], limit: number) {
  const events = items.flatMap((it, i) => [
    { at: it.start, d: 1, i },
    { at: it.end, d: -1, i },
  ]);
  events.sort((a, b) => a.at - b.at || a.d - b.d);
  const active = new Set<number>();
  const out: { start: number; end: number; planIds: string[] }[] = [];
  let open: { start: number; plans: Set<string> } | null = null;
  for (const e of events) {
    if (e.d > 0) active.add(e.i);
    else active.delete(e.i);
    const over = active.size > limit;
    if (over) {
      const ids = [...active].map((i) => items[i]?.planId ?? '');
      if (open) ids.forEach((id) => open?.plans.add(id));
      else open = { start: e.at, plans: new Set(ids) };
    } else if (open) {
      if (e.at > open.start) out.push({ start: open.start, end: e.at, planIds: [...open.plans] });
      open = null;
    }
  }
  return out;
}

export class MockDaily {
  settings: DailySettingsDto;
  passwordSet = false;
  readonly sentEmails: string[][] = [];
  readonly reports: number[] = [];
  readonly imported: SshImportItem[] = [];

  constructor(
    private readonly engine: MockEngine,
    private readonly invalidate: (keys: string[][]) => void,
    onBattery = false,
    /** The plans with their destinations (the destinations decorate the engine's). */
    private readonly decorate: (plans: PlanDto[]) => PlanDto[] = (plans) => plans,
  ) {
    this.settings = {
      conditions: { acPowerOnly: true, avoidMetered: false, ssids: [] },
      wakeForCopies: false,
      report: { enabled: true, frequency: 'weekly', weekday: 1, dayOfMonth: 1, hour: 9, minute: 0, notify: true, email: false, webhook: false },
      emailAlerts: { runFailed: true, restoreFailed: true, lowSpace: true, hostKeyChanged: true, verificationFailed: true, runSucceeded: false },
      capabilities: {
        battery: true,
        networkCost: true,
        ssid: false,
        wake: 'needsPermission',
        wakeMessage: 'macOS solo deja programar el despertar con permisos de administrador (sudo pmset repeat wake …)',
      },
      power: { onBattery, network: 'unmetered' },
    };
  }

  private plans(now: number): PlanDto[] {
    return this.decorate(this.engine.listPlans(now));
  }

  getSettings(now: number): DailySettingsDto {
    const next = this.nextReport(now);
    return structuredClone({
      ...this.settings,
      ...(this.settings.email ? { email: { ...this.settings.email, passwordSet: this.passwordSet } } : {}),
      ...(next ? { nextReportAt: new Date(next).toISOString() } : {}),
    });
  }

  private nextReport(now: number): number | null {
    const r = this.settings.report;
    if (!r.enabled) return null;
    for (let d = 0; d < 40; d++) {
      const day = new Date(now + d * DAY);
      day.setHours(r.hour, r.minute, 0, 0);
      const iso = ((day.getDay() + 6) % 7) + 1;
      const ok = r.frequency === 'daily' || (r.frequency === 'weekly' && iso === r.weekday) || (r.frequency === 'monthly' && day.getDate() === r.dayOfMonth);
      if (ok && day.getTime() > now) return day.getTime();
    }
    return null;
  }

  update(input: UpdateDailySettingsInput): void {
    if (input.report && (input.report.weekday < 1 || input.report.weekday > 7)) throw new MockDailyError('invalid_value', 'report_weekday');
    if (input.email) {
      if (!input.email.to.length || input.email.to.some((a) => !/^[^\s@<>]+@[^\s@]+\.[^\s@]+$/.test(a))) throw new MockDailyError('invalid_value', 'email_to');
      if (!/^[^\s@<>]+@[^\s@]+\.[^\s@]+$/.test(input.email.from)) throw new MockDailyError('invalid_value', 'email_from');
    }
    const s = this.settings;
    this.settings = {
      ...s,
      ...(input.conditions ? { conditions: { ...input.conditions, ssids: input.conditions.ssids.map((x) => x.trim()).filter(Boolean) } } : {}),
      ...(input.wakeForCopies !== undefined ? { wakeForCopies: input.wakeForCopies } : {}),
      ...(input.report ? { report: input.report } : {}),
      ...(input.emailAlerts ? { emailAlerts: input.emailAlerts } : {}),
    };
    if (input.clearEmail) {
      delete this.settings.email;
      this.passwordSet = false;
    } else if (input.email) {
      this.settings.email = { ...input.email, passwordSet: this.passwordSet };
    }
    this.invalidate([['daily'], ['activity']]);
  }

  setPassword(password: string | null): void {
    if (!this.settings.email) throw new MockDailyError('not_found', 'email_server');
    this.passwordSet = password !== null && password !== '';
    this.invalidate([['daily']]);
  }

  testEmail(): string[] {
    const email = this.settings.email;
    if (!email) throw new MockDailyError('not_found', 'email_server');
    this.sentEmails.push(email.to);
    return email.to;
  }

  testHook(req: TestHookRequest): HookTestDto {
    const { program, args } = req.hook;
    if (!program.trim() || /\s/.test(program)) throw new MockDailyError('invalid_value', 'hook_program');
    if (args.some((a) => SECRET.test(a))) throw new MockDailyError('invalid_value', 'hook_secret');
    for (const a of args) {
      for (const m of a.matchAll(/\{([a-z_]+)\}/g)) {
        const name = m[1] ?? '';
        if (!VARIABLES.includes(name) || (name === 'outcome' && req.stage === 'before')) throw new MockDailyError('invalid_value', 'hook_variable');
      }
    }
    const server = this.engine.listServers().find((s) => s.id === req.serverId);
    if (!server?.accesses.some((a) => a === 'sftp' || a === 'local')) {
      return { ok: false, output: '', truncated: false, timedOut: false, durationMs: 12, error: 'the server has no SSH (SFTP) or local access' };
    }
    const vars: Record<string, string> = { plan: req.planName ?? 'prueba', server: server.name, run_id: 'test', outcome: 'succeeded' };
    const expanded = args.map((a) => a.replace(/\{([a-z_]+)\}/g, (_, n: string) => vars[n] ?? ''));
    const failing = program === 'false';
    return {
      ok: !failing,
      exitCode: failing ? 1 : 0,
      output: failing ? '' : `$ ${program} ${expanded.join(' ')}\n${expanded.join(' ')}\n`,
      truncated: false,
      timedOut: false,
      durationMs: 420,
    };
  }

  private conditionsOf(plan: PlanDto) {
    return plan.options.conditions ?? this.settings.conditions;
  }

  check(planId: string): RunConditionsCheckDto {
    const plan = this.plans(Date.now()).find((p) => p.id === planId);
    if (!plan) throw new MockDailyError('plan_not_found');
    const conditions = this.conditionsOf(plan);
    const power = this.settings.power;
    const unmet =
      conditions.acPowerOnly && power.onBattery === true
        ? ('onBattery' as const)
        : conditions.avoidMetered && power.network === 'metered'
          ? ('meteredNetwork' as const)
          : conditions.ssids.length > 0 && !conditions.ssids.includes(power.ssid ?? '')
            ? ('otherNetwork' as const)
            : undefined;
    return { met: unmet === undefined, ...(unmet ? { unmet } : {}), conditions, own: plan.options.conditions !== undefined, power };
  }

  deferred(now: number): DeferredRunDto[] {
    if (!this.settings.power.onBattery) return [];
    return this.plans(now)
      .filter((p) => p.enabled && p.schedule.kind !== 'manual' && this.check(p.id).unmet === 'onBattery')
      .slice(0, 2)
      .map((p) => {
        const since = now - 20 * MIN;
        return {
          planId: p.id,
          fireTime: new Date(since).toISOString(),
          reason: 'onBattery' as const,
          since: new Date(since).toISOString(),
          nextCheckAt: new Date(now + 5 * MIN).toISOString(),
          ...(p.nextRunAt ? { until: p.nextRunAt } : {}),
        };
      });
  }

  report(period: ReportPeriod, now: number): WeeklyReportDto {
    const to = period.to ? Date.parse(period.to) : now;
    const from = period.from ? Date.parse(period.from) : to - 7 * DAY;
    const plans = this.plans(now);
    const runs = { succeeded: 0, warnings: 0, failed: 0, cancelled: 0, storedBytes: 0 };
    const failures = new Map<string, WeeklyReportDto['failures'][number]>();
    for (const p of plans.filter((x) => x.enabled)) {
      for (const at of firesBetween(p.schedule, from, Math.min(to, now), 500)) {
        const kind = outcomeOf(p.id, at);
        if (kind === 'failed') {
          runs.failed += 1;
          const f = failures.get(p.id) ?? { planId: p.id, planName: p.name, serverName: p.serverName, failures: 0, lastAt: new Date(at).toISOString() };
          f.failures += 1;
          f.lastAt = new Date(at).toISOString();
          failures.set(p.id, f);
        } else {
          if (kind === 'warning') runs.warnings += 1;
          else runs.succeeded += 1;
          runs.storedBytes += Math.round(p.storedBytes / Math.max(1, p.versionsKept));
        }
      }
    }
    const stale = plans
      .filter((p) => p.enabled && p.lineState === 'error')
      .map((p) => ({ planId: p.id, planName: p.name, serverName: p.serverName, ...(p.lastRun ? { lastSuccessAt: p.lastRun.at } : {}), everySecs: 86_400 }));
    const used = plans.reduce((s, p) => s + p.storedBytes, 0);
    return {
      from: new Date(from).toISOString(),
      to: new Date(to).toISOString(),
      host: 'Mac mini de Ana',
      plans: plans.filter((p) => p.enabled).length,
      allGood: runs.failed === 0 && stale.length === 0,
      runs,
      failures: [...failures.values()].sort((a, b) => b.failures - a.failures),
      stale,
      storage: [{ name: platformWording('Este Mac'), usedBytes: used, growthBytes: Math.round(used * 0.06), freeBytes: 1_210_000_000_000, totalBytes: 2_000_000_000_000, level: 'ok' }],
      lowSpace: [{ subject: 'web-01', path: '/var/www', freeBytes: 3_100_000_000, totalBytes: 80_000_000_000, level: 'low' }],
      alerts: runs.failed > 0 ? [{ title: `Copia fallida · ${[...failures.values()][0]?.planName ?? ''}`, severity: 'critical', count: runs.failed }] : [],
      verification: { passes: 1, damaged: 0, damagedNow: 0 },
      // The restore drills are filled by the drill mock.
      drills: { passed: 0, failed: 0, skipped: 0, reduced: 0, failures: [] },
    };
  }

  sendReport(now: number): string[] {
    this.reports.push(now);
    const failed: string[] = [];
    if (this.settings.report.email && !this.settings.email) failed.push('email: not configured');
    return failed;
  }

  calendar(fromIso: string, toIso: string, now: number): CalendarDto {
    const from = Date.parse(fromIso);
    const to = Date.parse(toIso);
    const plans = this.plans(now);
    const servers = this.engine.listServers();
    const groups = this.engine.listServerGroups(now);
    const calendarPlans: CalendarPlanDto[] = [];
    const blocks: CalendarBlockDto[] = [];
    const live: { start: number; end: number; planId: string; serverId: string; destinations: string[] }[] = [];
    for (const p of plans) {
      const avg = Math.max(MIN, p.lastRun?.durationMs ?? 10 * MIN);
      const server = servers.find((s) => s.id === p.serverId);
      const group = groups.find((g) => g.id === p.groupId);
      const cron = p.schedule.kind === 'cron' ? p.schedule.expression : undefined;
      const simple = cron !== undefined && /^\d{1,2} \d{1,2} (\*|\d{1,2}) \* (\*|[\d,-]+)$/.test(cron);
      calendarPlans.push({
        planId: p.id,
        planName: p.name,
        serverId: p.serverId,
        serverName: p.serverName,
        ...(group ? { groupId: group.id, groupName: group.name } : {}),
        identity: p.serverIdentity ?? server?.identity ?? { hue: 163, source: 'accent' },
        enabled: p.enabled,
        lane: p.schedule.kind === 'manual' ? 'manual' : p.schedule.kind === 'whenConnected' ? 'onConnect' : 'scheduled',
        scheduleLabel: p.schedule.kind === 'cron' ? p.schedule.expression : p.schedule.kind === 'interval' ? `${p.schedule.everyMinutes} min` : '',
        ...(cron ? { cron } : {}),
        retime: p.schedule.kind === 'manual' || p.schedule.kind === 'whenConnected' ? 'none' : simple ? 'drag' : 'editor',
        averageSecs: Math.round(avg / 1000),
        estimated: p.lastRun === undefined,
      });
      if (!p.enabled || p.schedule.kind === 'manual' || p.schedule.kind === 'whenConnected') continue;
      // Like the backend: the primary and the copies, Este Mac apart (every task shares it).
      const destinations = (p.targets ?? []).map((t) => t.destinationId).filter((d) => d !== THIS_MAC_DESTINATION);
      for (const at of firesBetween(p.schedule, from, to, 400)) {
        const past = at + avg < now;
        const running = !past && at <= now;
        const kind: CalendarBlockDto['kind'] = past ? outcomeOf(p.id, at) : running ? 'running' : 'scheduled';
        blocks.push({ planId: p.id, start: new Date(at).toISOString(), end: new Date(at + avg).toISOString(), kind, ...(past ? { runId: `run-${p.id}-${at}` } : {}) });
        if (!past) live.push({ start: at, end: at + avg, planId: p.id, serverId: p.serverId, destinations });
      }
    }
    const overlaps: CalendarOverlapDto[] = [];
    for (const serverId of new Set(live.map((l) => l.serverId))) {
      for (const o of overLimit(live.filter((l) => l.serverId === serverId), 1)) {
        overlaps.push({ kind: 'server', start: new Date(o.start).toISOString(), end: new Date(o.end).toISOString(), planIds: o.planIds, serverId, limit: 1 });
      }
    }
    for (const o of overLimit(live, 4)) {
      overlaps.push({ kind: 'concurrency', start: new Date(o.start).toISOString(), end: new Date(o.end).toISOString(), planIds: o.planIds, limit: 4 });
    }
    for (const destination of new Set(live.flatMap((l) => l.destinations))) {
      for (const o of overLimit(live.filter((l) => l.destinations.includes(destination)), 1)) {
        overlaps.push({ kind: 'destination', start: new Date(o.start).toISOString(), end: new Date(o.end).toISOString(), planIds: o.planIds, destination, limit: 1 });
      }
    }
    const bands: CalendarBandDto[] = [];
    for (let d = new Date(from); d.getTime() < to; d = new Date(d.getTime() + DAY)) {
      const s = new Date(d);
      s.setHours(1, 0, 0, 0);
      const e = new Date(d);
      e.setHours(6, 0, 0, 0);
      if (e.getTime() > from && s.getTime() < to) bands.push({ kind: 'verification', start: new Date(Math.max(s.getTime(), from)).toISOString(), end: new Date(Math.min(e.getTime(), to)).toISOString() });
    }
    const pause = this.engine.schedulePause;
    if (pause && (pause.until === undefined || pause.until > now)) {
      bands.push({ kind: 'pause', start: new Date(Math.max(pause.since, from)).toISOString(), end: new Date(Math.min(pause.until ?? to, to)).toISOString() });
    }
    blocks.sort((a, b) => a.start.localeCompare(b.start));
    return { from: fromIso, to: toIso, now: new Date(now).toISOString(), plans: calendarPlans, blocks, overlaps, bands, maxConcurrentRuns: 4 };
  }

  retime(req: RetimeRequest, now: number): RetimePreviewDto {
    const plan = this.plans(now).find((p) => p.id === req.planId);
    if (!plan) throw new MockDailyError('plan_not_found');
    if (plan.schedule.kind !== 'cron') return { supported: false, next: [], reason: plan.schedule.kind };
    const [, , dom, month, dow] = plan.schedule.expression.split(/\s+/);
    const fromD = new Date(req.from);
    const toD = new Date(req.to);
    const sameDay = fromD.toDateString() === toD.toDateString();
    let newDom = dom ?? '*';
    let newDow = dow ?? '*';
    if (month !== '*' || !/^\d+$/.test(plan.schedule.expression.split(/\s+/)[0] ?? '') || !/^\d+$/.test(plan.schedule.expression.split(/\s+/)[1] ?? '')) {
      return { supported: false, next: [], reason: 'cron' };
    }
    if (!sameDay) {
      if (dom === '*' && dow === '*') {
        // daily: only the time
      } else if (dom === '*' && /^\d$/.test(dow ?? '')) newDow = String(toD.getDay());
      else if (dow === '*' && /^\d+$/.test(dom ?? '') && toD.getDate() <= 28) newDom = String(toD.getDate());
      else return { supported: false, next: [], reason: 'cron' };
    }
    const cron = `${toD.getMinutes()} ${toD.getHours()} ${newDom} * ${newDow}`;
    const next = nextFires({ kind: 'cron', expression: cron }, now, 5).map((t) => new Date(t).toISOString());
    const hh = String(toD.getHours()).padStart(2, '0');
    const mm = String(toD.getMinutes()).padStart(2, '0');
    return { supported: true, cron, scheduleLabel: `${newDow === '*' && newDom === '*' ? 'Cada día' : 'Programada'} a las ${hh}:${mm}`, next };
  }

  sshPreview(): SshImportPreviewDto {
    const existing = this.engine.listServers();
    const taken = new Set(existing.map((s) => s.name.toLowerCase()));
    const free = (name: string) => {
      if (!taken.has(name.toLowerCase())) return name;
      for (let n = 2; ; n++) if (!taken.has(`${name} (${n})`.toLowerCase())) return `${name} (${n})`;
    };
    const hosts = [
      { alias: 'tienda-prod', host: 'tienda.example.com', user: 'deploy', port: 22, identityFile: '~/.ssh/id_ed25519', warnings: [] as string[], line: 4 },
      { alias: 'blog', host: '10.0.4.20', user: 'ana', port: 2222, identityFile: '~/.ssh/id_blog', warnings: [], line: 10 },
      { alias: 'db-interna', host: 'db.internal', user: 'backup', port: 22, identityFile: '~/.ssh/id_ed25519', proxyJump: 'bastion', jump: { host: 'bastion.example.com', port: 22, user: 'jump', identityFile: '~/.ssh/id_ed25519' }, warnings: [], line: 16 },
      { alias: 'raspberry', host: 'raspberrypi.local', user: 'ana', port: 22, identityFile: '~/.ssh/id_ed25519', warnings: ['defaultUser', 'keyMissing'], line: 22 },
      { alias: existing[0]?.name ?? 'web-01', host: existing[0]?.host ?? '10.0.0.12', user: 'deploy', port: 22, identityFile: '~/.ssh/id_ed25519', warnings: [], line: 28 },
    ];
    return {
      path: '~/.ssh/config',
      found: true,
      agentAvailable: true,
      hosts: hosts.map((h) => {
        const byName = existing.find((s) => s.name.toLowerCase() === h.alias.toLowerCase());
        const byHost = existing.find((s) => s.host === h.host);
        const status = byName ? ('existsByName' as const) : byHost ? ('existsByHost' as const) : ('new' as const);
        const ex = byName ?? byHost;
        return {
          ...h,
          status,
          ...(ex ? { existingServerId: ex.id } : {}),
          suggestedName: free(h.alias),
          importable: true,
          file: '~/.ssh/config',
        };
      }),
      skipped: [
        { pattern: '*', reason: 'wildcard' },
        { pattern: '*.example.com', reason: 'wildcard' },
      ],
    };
  }

  sshImport(items: SshImportItem[]): SshImportResultDto {
    const preview = this.sshPreview();
    const result: SshImportResultDto = { created: [], skipped: [] };
    for (const item of items) {
      const host = preview.hosts.find((h) => h.alias === item.alias);
      if (!host) {
        result.skipped.push({ pattern: item.alias, reason: 'notFound' });
        continue;
      }
      try {
        const id = this.engine.registerServer(
          {
            name: item.name,
            host: host.host,
            accesses: [{ kind: 'sftp', port: host.port, user: host.user ?? 'root', auth: 'key', privateKeyPath: host.identityFile ?? '~/.ssh/id_ed25519' }],
            ...(item.groupId ? { groupId: item.groupId } : {}),
          },
          Date.now(),
        );
        this.imported.push(item);
        result.created.push({ alias: item.alias, serverId: id, name: item.name });
      } catch (e) {
        result.skipped.push({ pattern: item.alias, reason: e instanceof Error ? e.message : 'error' });
      }
    }
    this.invalidate([['servers'], ['schematic']]);
    return result;
  }
}
