/**
 * The operations (SDD §10.8) in the mock: the webhook (RF-21), the verification of versions (RF-22),
 * `RebuildCatalog` (RF-25) and the export / import of the configuration (SDD §9.5).
 * It works on the same world as the engine and through its public commands, so the
 * read models stay coherent; an import is all or nothing (the world is restored if
 * any step fails).
 */
import type { AccessInputDto, AccessKind, AppearanceDto, IconRef, LoginLender, RetentionPolicyDto, ScheduleDto, ServerInputDto, SourceDto, TunnelInputDto, VersionDto } from '../contracts';
import type {
  ExportConfigRequestDto,
  ExportConfigResultDto,
  ImportActionDto,
  ImportItemDto,
  ImportPreviewDto,
  ImportRequestDto,
  ImportResultDto,
  ImportTallyDto,
  RebuildEntryDto,
  RebuildPreviewDto,
  RebuildResultDto,
  VersionIntegrityDto,
  WebhookTestDto,
} from '../contracts-ops';
import { ICON_LIBRARY } from '@/design-system/iconLibrary';
import { passwordAccepted } from '@/features/destinations/model/crypto';
import { validateRetention } from '../retention-format';
import { validateSchedule } from '../schedule';
import {
  buildConfigXml,
  colorFromXml,
  parseConfigXml,
  passwordOpens,
  settingsFromXml,
  unseal,
  type Attrs,
  type XmlAccess,
  type XmlConfig,
  type XmlServer,
  type XmlTask,
} from './config-xml';
import { EngineError, type MockEngine } from './engine';
import { makeVersion } from './history';
import { createRandom } from './random';
import { DAY, type MockPlan, type MockWorld } from './world';

const iso = (ms: number) => new Date(ms).toISOString();

function seedOf(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return h >>> 0;
}

/** Versions the simulated re-hash finds damaged (deterministic per id). */
export function isDamagedOnDisk(versionId: string): boolean {
  return seedOf(versionId) % 31 === 0;
}

/** "https://hooks.example.com/…": what the settings show of a stored URL. */
export function redactWebhook(url: string): string {
  try {
    const u = new URL(url);
    return `${u.protocol}//${u.host}/…`;
  } catch {
    return '…';
  }
}

const KINDS: readonly AccessKind[] = ['mysql', 'postgres', 'sftp', 'ftp', 'local'];
const EMPTY_TALLY = (): ImportTallyDto => ({ created: 0, replaced: 0, copied: 0, skipped: 0 });
const VERSIONS_PER_TICK = 1;

interface DiskState {
  /** Version files that are gone from the repository. */
  gone: Set<string>;
  /** Files on disk the registry does not know (for existing plans). */
  orphans: { planId: string; at: number }[];
  /** A version of a task that no longer exists. */
  unassigned: RebuildEntryDto[];
  unreadable: { file: string; reason: string; locked: boolean }[];
}

interface Pass {
  queue: string[];
}

export class MockOps {
  private webhookUrl: string | null = null;
  private pass: Pass | null = null;
  private disk: DiskState | null = null;
  private ticks = 0;

  constructor(
    private readonly world: MockWorld,
    private readonly engine: MockEngine,
  ) {}

  // =========================================================================
  // Webhook (RF-21)
  // =========================================================================

  setWebhook(url: string | null, now: number): void {
    const n = this.world.settings.notifications;
    if (!n) throw new EngineError('unsupported');
    if (url !== null) {
      const trimmed = url.trim();
      if (!/^https?:\/\/[^\s/]+/i.test(trimmed) || trimmed.length > 2048) throw new EngineError('invalid_input');
      this.webhookUrl = trimmed;
      n.webhook = redactWebhook(trimmed);
      this.engine.journal({ at: now, category: 'config', level: 'info', message: `Webhook configurado: ${n.webhook}` });
    } else {
      this.webhookUrl = null;
      n.webhook = null;
      this.engine.journal({ at: now, category: 'config', level: 'info', message: 'Webhook eliminado' });
    }
    this.engine.invalidated.emit({ keys: [['settings'], ['activity']] });
  }

  testWebhook(url: string | null): WebhookTestDto {
    const target = (url ?? this.webhookUrl)?.trim();
    if (!target) throw new EngineError('invalid_input');
    if (!/^https?:\/\/[^\s/]+/i.test(target)) throw new EngineError('invalid_input');
    if (/fail|error|500/i.test(target)) return { ok: false, status: 500, error: 'HTTP 500 Internal Server Error' };
    if (/localhost:1\b|unreachable|\.invalid/i.test(target)) return { ok: false, status: null, error: 'Conexión rechazada' };
    return { ok: true, status: 200, error: null };
  }

  // =========================================================================
  // Verification (RF-22)
  // =========================================================================

  private allVersions(): { plan: MockPlan; version: VersionDto }[] {
    return [...this.world.plans, ...this.world.deletedPlans].flatMap((plan) => plan.versions.map((version) => ({ plan, version })));
  }

  /** Re-hashes one version: `available`, `corrupt` or `missing`. */
  verifyVersion(versionId: string, now: number): VersionIntegrityDto {
    const found = this.allVersions().find((x) => x.version.id === versionId);
    if (!found) throw new EngineError('version_not_found');
    const { plan, version } = found;
    if (version.status === 'deleted') throw new EngineError('version_deleted');
    const before = version.status;
    const status = this.disk?.gone.has(versionId) ? 'missing' : isDamagedOnDisk(versionId) || before === 'corrupt' ? 'corrupt' : 'available';
    version.status = status;
    const name = `${version.file} (${plan.name})`;
    if (status === 'available') {
      this.engine.journal({ at: now, category: 'system', level: 'info', serverId: version.serverId, planId: version.planId, versionId, message: `Versión verificada: ${name}` });
    } else {
      this.engine.journal({
        at: now,
        category: 'system',
        level: 'error',
        serverId: version.serverId,
        planId: version.planId,
        versionId,
        message: status === 'corrupt' ? `Versión corrupta: el SHA-256 de ${name} no coincide` : `Versión desaparecida: ${name} no está en el repositorio`,
      });
      if (before !== status) {
        this.engine.notify('verificationFailed', {
          level: 'error',
          title: status === 'corrupt' ? 'Versión corrupta' : 'Versión desaparecida',
          body: `${plan.name}: ${version.file}`,
          target: { kind: 'version', versionId },
        });
      }
    }
    this.engine.invalidated.emit({ keys: [['versions'], ['schematic'], ['plan', version.planId], ['plans'], ['activity']] });
    return { versionId, status, index: version.kind === 'files' ? 'ok' : 'absent', checkedAt: iso(now) };
  }

  /** A pass over every live version, a few per tick. `false` while one is running. */
  startVerification(now: number): boolean {
    const v = this.world.settings.verification;
    if (!v || this.pass) return false;
    const queue = this.allVersions()
      .filter(({ version }) => version.status !== 'deleted')
      .map(({ version }) => version.id);
    this.pass = { queue };
    v.running = true;
    v.checked = 0;
    v.total = queue.length;
    this.engine.journal({ at: now, category: 'system', level: 'info', message: `Verificación de ${queue.length} versiones iniciada` });
    this.engine.invalidated.emit({ keys: [['settings'], ['activity']] });
    return true;
  }

  tick(now: number): void {
    const v = this.world.settings.verification;
    if (!this.pass || !v) return;
    for (const id of this.pass.queue.splice(0, VERSIONS_PER_TICK)) {
      const found = this.allVersions().find((x) => x.version.id === id);
      if (found && found.version.status !== 'deleted') this.verifyQuietly(found.plan, found.version, now);
      v.checked++;
    }
    this.ticks++;
    if (this.pass.queue.length === 0) {
      this.pass = null;
      v.running = false;
      v.lastPassAt = iso(now);
      v.nextPassAt = iso(now + v.everyDays * DAY);
      const damaged = this.allVersions().filter(({ version }) => version.status === 'corrupt' || version.status === 'missing').length;
      this.engine.journal({ at: now, category: 'system', level: damaged > 0 ? 'warn' : 'info', message: `Verificación terminada: ${v.checked} versiones, ${damaged} con problemas` });
      this.engine.invalidated.emit({ keys: [['settings'], ['versions'], ['schematic'], ['plans'], ['activity']] });
    } else if (this.ticks % 5 === 0) {
      this.engine.invalidated.emit({ keys: [['settings']] });
    }
  }

  private verifyQuietly(plan: MockPlan, version: VersionDto, now: number): void {
    const status = this.disk?.gone.has(version.id) ? 'missing' : isDamagedOnDisk(version.id) || version.status === 'corrupt' ? 'corrupt' : 'available';
    if (status !== version.status && status !== 'available') {
      this.engine.notify('verificationFailed', {
        level: 'error',
        title: status === 'corrupt' ? 'Versión corrupta' : 'Versión desaparecida',
        body: `${plan.name}: ${version.file}`,
        target: { kind: 'version', versionId: version.id },
      });
      this.engine.journal({ at: now, category: 'system', level: 'error', serverId: version.serverId, planId: version.planId, versionId: version.id, message: `Versión ${status === 'corrupt' ? 'corrupta' : 'desaparecida'}: ${version.file} (${plan.name})` });
    }
    version.status = status;
  }

  // =========================================================================
  // RebuildCatalog (RF-25)
  // =========================================================================

  /** What the simulated repository holds besides the registry (fixed once observed). */
  private diskState(): DiskState {
    if (this.disk) return this.disk;
    const random = createRandom(13);
    const gone = new Set<string>();
    const withHistory = this.world.plans.filter((p) => p.versions.filter((v) => v.status === 'available' && !v.pinned).length >= 3);
    const victim = withHistory[0]?.versions.filter((v) => v.status === 'available' && !v.pinned).at(-1);
    if (victim) gone.add(victim.id);
    const orphans = withHistory.slice(0, 2).map((p) => ({ planId: p.resource.id, at: Date.parse(p.versions.at(-1)?.createdAt ?? iso(Date.now())) - DAY - Math.round(random() * 3_600_000) }));
    this.disk = {
      gone,
      orphans,
      unassigned: [
        { file: 'old-mail/db-mailbox/2026-03-02_031500.zip', planName: 'mailbox (MySQL)', serverName: 'old-mail', createdAt: '2026-03-02T03:15:00.000Z', storedBytes: 182_000_000, source: 'index' },
      ],
      unreadable: [{ file: 'web-01/fs-var-www/2026-09-14_040000.zip', reason: 'Falta su fichero .sha256 y el zip no tiene índice', locked: false },
        { file: 'web-01/db-shop/2026-09-15_031500.zip.age', reason: 'copia cifrada: desbloquea el destino y vuelve a reconstruir el registro', locked: true },
      ],
    };
    return this.disk;
  }

  private entryOf(plan: MockPlan, v: VersionDto, source: RebuildEntryDto['source']): RebuildEntryDto {
    return { file: `${v.serverName}/${v.absolutePath.split('/').at(-2) ?? ''}/${v.file}`, planName: plan.name, serverName: v.serverName, createdAt: v.createdAt, storedBytes: v.storedSize, source };
  }

  previewRebuild(): RebuildPreviewDto {
    const disk = this.diskState();
    const toMarkMissing: RebuildEntryDto[] = [];
    const toRecover: RebuildEntryDto[] = [];
    let unchanged = 0;
    for (const { plan, version } of this.allVersions()) {
      if (version.status === 'deleted') continue;
      if (disk.gone.has(version.id)) {
        if (version.status !== 'missing') toMarkMissing.push(this.entryOf(plan, version, 'catalog'));
      } else if (version.status === 'missing') toRecover.push(this.entryOf(plan, version, 'manifest'));
      else unchanged++;
    }
    const toAdd = disk.orphans.flatMap(({ planId, at }) => {
      const plan = this.world.plans.find((p) => p.resource.id === planId);
      if (!plan) return [];
      const server = this.world.servers.find((s) => s.id === plan.resource.serverId);
      const v = this.orphanVersion(plan, server?.name ?? '', at);
      return [this.entryOf(plan, v, plan.resource.kind === 'files' ? 'index' : 'manifest')];
    });
    return {
      scanned: unchanged + toRecover.length + toAdd.length + disk.unassigned.length + disk.unreadable.length,
      unchanged,
      toAdd,
      toMarkMissing,
      toRecover,
      unassigned: disk.unassigned,
      unreadable: disk.unreadable,
    };
  }

  private orphanVersion(plan: MockPlan, serverName: string, at: number): VersionDto {
    return makeVersion({ random: createRandom(seedOf(`${plan.resource.id}:${at}`)), plan, serverName, repositoryPath: this.world.local.repositoryPath, at, durationMs: 0, trigger: 'scheduled' });
  }

  /** Versions found on the disk without an entry (the catalog of a recovered destination). */
  addOrphans(plans: readonly MockPlan[], perPlan: number, now: number): void {
    const disk = this.diskState();
    for (const plan of plans) {
      for (let i = 0; i < perPlan; i++) disk.orphans.push({ planId: plan.resource.id, at: now - (i + 1) * DAY - 3 * 3_600_000 });
    }
  }

  rebuild(now: number): RebuildResultDto {
    const preview = this.previewRebuild();
    const disk = this.diskState();
    let markedMissing = 0;
    let recovered = 0;
    for (const { version } of this.allVersions()) {
      if (version.status === 'deleted') continue;
      if (disk.gone.has(version.id) && version.status !== 'missing') {
        version.status = 'missing';
        markedMissing++;
      } else if (!disk.gone.has(version.id) && version.status === 'missing') {
        version.status = 'available';
        recovered++;
      }
    }
    for (const { planId, at } of disk.orphans) {
      const plan = this.world.plans.find((p) => p.resource.id === planId);
      if (!plan) continue;
      const server = this.world.servers.find((s) => s.id === plan.resource.serverId);
      plan.versions.push(this.orphanVersion(plan, server?.name ?? '', at));
      plan.versions.sort((a, b) => (a.createdAt < b.createdAt ? 1 : -1));
    }
    disk.orphans = [];
    this.engine.journal({
      at: now,
      category: 'system',
      level: 'info',
      message: `Registro reconstruido: ${preview.toAdd.length} añadidas, ${markedMissing} desaparecidas, ${recovered} recuperadas`,
    });
    this.engine.invalidated.emit({ keys: [['versions'], ['schematic'], ['plans'], ['plan'], ['activity']] });
    return { added: preview.toAdd.length, markedMissing, recovered };
  }

  // =========================================================================
  // Configuration XML (SDD §9.5)
  // =========================================================================

  exportConfig(req: ExportConfigRequestDto, now: number): ExportConfigResultDto {
    if (req.secrets.mode === 'encrypt' && !passwordAccepted(req.secrets.password)) throw new EngineError('invalid_input');
    const { xml, counts } = buildConfigXml(this.world, req.selection, req.secrets, now);
    // E2E seam: the mock cannot write files; the test reads what would be saved.
    // `as`: a test seam on the global object (no type declares it).
    (globalThis as { __arkaLastExport?: string }).__arkaLastExport = xml;
    const day = iso(now).slice(0, 10);
    this.engine.journal({ at: now, category: 'config', level: 'info', message: `Configuración exportada: ${counts.servers} servidores y ${counts.tasks} tareas` });
    this.engine.invalidated.emit({ keys: [['activity']] });
    return { path: `~/Downloads/arka-config-${day}.xml`, counts };
  }

  previewImport(xml: string, password: string | null): ImportPreviewDto {
    const doc = parseConfigXml(xml);
    const encrypted = doc.encryption !== null;
    if (encrypted && password !== null && doc.encryption && !passwordOpens(doc.encryption, password)) throw new EngineError('wrong_password');
    const items = this.items(doc);
    return {
      formatVersion: doc.version,
      exportedAt: doc.exportedAt,
      appVersion: doc.appVersion,
      encrypted,
      needsPassword: encrypted && password === null,
      items,
      counts: {
        new: items.filter((i) => i.status === 'new').length,
        conflicts: items.filter((i) => i.status === 'conflict').length,
        invalid: items.filter((i) => i.status === 'invalid').length,
      },
    };
  }

  /** New, existing and invalid items of a document (the same rules the import applies). */
  private items(doc: XmlConfig): ImportItemDto[] {
    const out: ImportItemDto[] = [];
    const groupName = new Map(doc.groups.map((g) => [g.attrs.id ?? '', g.attrs.name ?? '']));
    for (const g of doc.groups) {
      const name = (g.attrs.name ?? '').trim();
      const existing = this.world.groups.find((x) => x.name.toLowerCase() === name.toLowerCase() || x.id === g.attrs.id);
      const reason = !name ? 'El grupo no tiene nombre' : name.length > 40 ? 'El nombre del grupo tiene más de 40 caracteres' : colorFromXml(g.appearance.color) === 'invalid' ? `Color desconocido: ${g.appearance.color ?? ''}` : null;
      out.push(this.item(`group:${g.attrs.id ?? name}`, 'group', name, null, reason, existing?.name ?? null, 0));
    }
    const serverNames = new Map<string, string>();
    for (const s of doc.servers) {
      const name = (s.attrs.name ?? '').trim();
      serverNames.set(s.attrs.id ?? '', name);
      const existing = this.world.servers.find((x) => x.name.toLowerCase() === name.toLowerCase() || x.id === s.attrs.id);
      const secrets = s.accesses.reduce((n, a) => n + a.secrets.length + (a.tunnel?.secrets.length ?? 0), 0);
      out.push(this.item(`server:${s.attrs.id ?? name}`, 'server', name, s.attrs.group ? (groupName.get(s.attrs.group) ?? null) : null, this.serverIssue(s), existing?.name ?? null, secrets));
    }
    for (const t of doc.tasks) {
      const name = (t.attrs.name ?? '').trim();
      const serverXml = doc.servers.find((s) => s.attrs.id === t.attrs.server);
      const serverName = serverNames.get(t.attrs.server ?? '') ?? null;
      const target = serverName ? this.world.servers.find((x) => x.name.toLowerCase() === serverName.toLowerCase()) : undefined;
      const existing = this.world.plans.find((p) => p.resource.id === t.attrs.id || (target && p.resource.serverId === target.id && p.name.toLowerCase() === name.toLowerCase()));
      const reason = !serverXml ? 'Su servidor no está en el fichero' : this.taskIssue(t, serverXml);
      out.push(this.item(`task:${t.attrs.id ?? name}`, 'task', name, serverName, reason, existing?.name ?? null, 0));
    }
    if (doc.settings) out.push(this.item('settings', 'settings', 'Ajustes', null, null, 'Ajustes', doc.settings.webhook ? 1 : 0));
    return out;
  }

  private item(key: string, kind: ImportItemDto['kind'], name: string, parent: string | null, reason: string | null, existing: string | null, secrets: number): ImportItemDto {
    return { key, kind, name, parent, status: reason ? 'invalid' : existing ? 'conflict' : 'new', existing: reason ? null : existing, reason, secrets };
  }

  private serverIssue(s: XmlServer): string | null {
    const name = (s.attrs.name ?? '').trim();
    if (!name) return 'El servidor no tiene nombre';
    if (!(s.attrs.host ?? '').trim()) return 'El servidor no tiene host';
    if (s.accesses.length === 0) return 'El servidor no tiene ningún acceso';
    const kinds = s.accesses.map((a) => a.attrs.kind ?? '');
    // `as`: only to ask `includes`; the answer is what validates it.
    for (const kind of kinds) if (!KINDS.includes(kind as AccessKind)) return `Tipo de acceso desconocido: ${kind}`;
    if (new Set(kinds).size !== kinds.length) return 'Hay dos accesos del mismo tipo';
    for (const a of s.accesses) {
      if (a.attrs.kind === 'local') continue;
      const port = Number(a.attrs.port);
      if (!Number.isInteger(port) || port < 1 || port > 65535) return `Puerto no válido en ${a.attrs.kind ?? ''}: ${a.attrs.port ?? ''}`;
      if (!(a.attrs.user ?? '').trim()) return `Falta el usuario de ${a.attrs.kind ?? ''}`;
    }
    if (colorFromXml(s.appearance.color) === 'invalid') return `Color desconocido: ${s.appearance.color ?? ''}`;
    return null;
  }

  private taskIssue(t: XmlTask, server: XmlServer): string | null {
    if (!(t.attrs.name ?? '').trim()) return 'La tarea no tiene nombre';
    const source = this.sourceOf(t);
    if (typeof source === 'string') return source;
    if (!server.accesses.some((a) => a.attrs.kind === source.access)) return `El servidor no tiene acceso ${source.access}`;
    const schedule = this.scheduleOf(t.schedule);
    if (typeof schedule === 'string' || validateSchedule(schedule, Date.now()) !== null) return 'Programación no válida';
    if (validateRetention(this.retentionOf(t)).length > 0) return 'Retención no válida';
    return null;
  }

  private sourceOf(t: XmlTask): SourceDto | string {
    const s = t.source;
    if (!s) return 'La tarea no tiene recurso';
    const access = s.attrs.access ?? '';
    if (s.attrs.kind === 'database') {
      if (access !== 'mysql' && access !== 'postgres') return `Acceso no válido para una base de datos: ${access}`;
      if (!(s.attrs.database ?? '').trim()) return 'Falta el nombre de la base de datos';
      const all = s.tablesMode !== 'only';
      return { kind: 'database', access, database: s.attrs.database ?? '', selection: { all, tables: all ? [] : s.tables, structureOnly: s.excludeData } };
    }
    if (s.attrs.kind === 'files') {
      if (access !== 'sftp' && access !== 'ftp' && access !== 'local') return `Acceso no válido para ficheros: ${access}`;
      if (!(s.attrs.root ?? '').startsWith('/')) return `Ruta no válida: ${s.attrs.root ?? ''}`;
      return {
        kind: 'files',
        access,
        root: s.attrs.root ?? '/',
        include: s.include,
        exclude: s.exclude,
        followSymlinks: s.attrs['follow-symlinks'] === 'true',
        preserveMetadata: s.attrs['preserve-metadata'] !== 'false',
        respectArkaignore: s.attrs['respect-arkaignore'] !== 'false',
        respectGitignore: s.attrs['respect-gitignore'] === 'true',
      };
    }
    return `Tipo de recurso desconocido: ${s.attrs.kind ?? ''}`;
  }

  private scheduleOf(a: Attrs): ScheduleDto | string {
    if (a.kind === 'manual' || a.kind === undefined) return { kind: 'manual' };
    if (a.kind === 'cron') return a.expression ? { kind: 'cron', expression: a.expression } : 'cron';
    if (a.kind === 'interval') {
      const secs = Number(a['every-secs']);
      return Number.isInteger(secs) && secs > 0 ? { kind: 'interval', everyMinutes: Math.max(1, Math.round(secs / 60)) } : 'interval';
    }
    return 'kind';
  }

  private retentionOf(t: XmlTask): RetentionPolicyDto {
    const num = (raw: string | undefined) => (raw !== undefined && raw !== '' ? Number(raw) : undefined);
    const r = t.retention;
    const out: RetentionPolicyDto = { minKeep: num(r['min-keep']) ?? 1 };
    const keepLast = num(r['keep-last']);
    if (keepLast !== undefined) out.keepLast = keepLast;
    const within = num(r['keep-within-days']);
    if (within !== undefined) out.keepWithinDays = within;
    const max = num(r['max-total-bytes']);
    if (max !== undefined) out.maxTotalBytes = max;
    if (t.gfs) out.gfs = { daily: num(t.gfs.daily) ?? 0, weekly: num(t.gfs.weekly) ?? 0, monthly: num(t.gfs.monthly) ?? 0, yearly: num(t.gfs.yearly) ?? 0 };
    return out;
  }

  private accessInput(a: XmlAccess, password: string | null, missing: () => void): AccessInputDto {
    const secret = (list: { ref: string; value: string }[], ref: string): string | undefined => {
      const found = list.find((s) => s.ref === ref);
      if (!found || password === null) return undefined;
      return unseal(password, found.value) ?? undefined;
    };
    // `as`: invalid servers (unknown kinds) never reach the import (`serverIssue`).
    const kind = (a.attrs.kind ?? 'local') as AccessKind;
    const port = Number(a.attrs.port);
    const user = a.attrs.user ?? '';
    if (kind === 'local') {
      const path = a.attrs.folder;
      if (!path) return { kind: 'local' };
      const { 'volume-uuid': uuid, 'volume-root': relativeRoot, 'volume-label': label } = a.attrs;
      return { kind: 'local', folder: { path, ...(uuid && relativeRoot ? { volume: { uuid, relativeRoot, label: label ?? '' } } : {}) } };
    }
    const credentials = a.attrs.credentials;
    const lender: LoginLender | undefined = credentials === 'sftp' || credentials === 'ftp' ? credentials : undefined;
    const shared: { loginFrom?: LoginLender } = lender ? { loginFrom: lender } : {};
    if (kind === 'mysql' || kind === 'postgres') {
      const pw = secret(a.secrets, 'password');
      if (!pw && !lender) missing();
      const t = a.tunnel;
      const tls = a.attrs.tls === 'disabled' || a.attrs.tls === 'required' ? a.attrs.tls : 'preferred';
      // Format 1 before "same server": no `via` = a bastion with its own login.
      const where = t
        ? {
            via: t.attrs.via === 'server' ? ('server' as const) : ('bastion' as const),
            ...(t.attrs.via === 'server' ? {} : { host: t.attrs.host ?? '' }),
            ...(t.attrs['db-host'] ? { dbHost: t.attrs['db-host'] } : {}),
          }
        : undefined;
      const tunnel: TunnelInputDto | undefined =
        !t || !where
          ? undefined
          : t.attrs.credentials === 'sftp'
            ? { ...where, credentials: 'sftp' }
            : t.attrs.auth === 'privateKey'
              ? { ...where, credentials: 'own', port: Number(t.attrs.port ?? 22), user: t.attrs.user ?? '', auth: 'key', privateKeyPath: t.attrs['key-path'] ?? '', ...(secret(t.secrets, 'tunnel-passphrase') ? { passphrase: secret(t.secrets, 'tunnel-passphrase') ?? '' } : {}) }
              : { ...where, credentials: 'own', port: Number(t.attrs.port ?? 22), user: t.attrs.user ?? '', auth: 'password', ...(secret(t.secrets, 'tunnel-password') ? { password: secret(t.secrets, 'tunnel-password') ?? '' } : {}) };
      return { kind, port, user, tls, ...(pw ? { password: pw } : {}), ...(tunnel ? { tunnel } : {}), ...shared };
    }
    if (kind === 'sftp') {
      if (a.attrs.auth === 'privateKey') {
        const pass = secret(a.secrets, 'passphrase');
        return { kind: 'sftp', port, user, auth: 'key', privateKeyPath: a.attrs['key-path'] ?? '', ...(pass ? { passphrase: pass } : {}) };
      }
      const pw = secret(a.secrets, 'password');
      if (!pw) missing();
      return { kind: 'sftp', port, user, auth: 'password', ...(pw ? { password: pw } : {}) };
    }
    const pw = secret(a.secrets, 'password');
    if (!pw && !lender) missing();
    const security = a.attrs.security === 'plain' || a.attrs.security === 'implicitTls' ? a.attrs.security : 'explicitTls';
    return { kind: 'ftp', port, user, security, ...(pw ? { password: pw } : {}), ...shared };
  }

  private unique(base: string, taken: (name: string) => boolean): string {
    for (let n = 2; ; n++) {
      const name = `${base} (${n})`;
      if (!taken(name)) return name;
    }
  }

  importConfig(req: ImportRequestDto, now: number): ImportResultDto {
    const doc = parseConfigXml(req.xml);
    if (doc.encryption) {
      if (req.password === null) throw new EngineError('password_required');
      if (!passwordOpens(doc.encryption, req.password)) throw new EngineError('wrong_password');
    }
    const snapshot = structuredClone(this.world);
    try {
      return this.apply(doc, req, now);
    } catch (error) {
      // All or nothing: the world goes back to what it was.
      Object.assign(this.world, snapshot);
      throw error;
    }
  }

  private apply(doc: XmlConfig, req: ImportRequestDto, now: number): ImportResultDto {
    const items = new Map(this.items(doc).map((i) => [i.key, i]));
    const decide = (key: string): ImportActionDto => req.decisions.find((d) => d.key === key)?.action ?? req.defaultAction;
    const result: ImportResultDto = { groups: EMPTY_TALLY(), servers: EMPTY_TALLY(), destinations: EMPTY_TALLY(), tasks: EMPTY_TALLY(), settings: false, images: 0, pausedTasks: 0, missingSecrets: [], missingDestinationSecrets: [] };
    const password = doc.encryption ? req.password : null;

    // Images first: the appearance points to them by content.
    const imageIds = new Map<string, string>();
    for (const img of doc.images) {
      const key = img.attrs.sha256 ?? '';
      const existing = Object.entries(this.world.images).find(([, v]) => v.key === key);
      if (existing) imageIds.set(key, existing[0]);
      else {
        const id = `img-${seedOf(key).toString(16)}`;
        this.world.images[id] = { url: `data:${img.attrs.mime ?? 'image/png'};base64,${img.data}`, key, createdAt: now };
        imageIds.set(key, id);
        result.images++;
      }
    }
    const appearanceOf = (a: Attrs): AppearanceDto => {
      const out: AppearanceDto = {};
      const color = colorFromXml(a.color);
      if (color && color !== 'invalid') out.color = color;
      const icon = a.icon;
      let ref: IconRef | undefined;
      if (icon?.startsWith('lib:') && ICON_LIBRARY.some((i) => i.key === icon.slice(4))) ref = { kind: 'library', key: icon.slice(4) };
      if (icon?.startsWith('img:') && imageIds.has(icon.slice(4))) ref = { kind: 'image', id: imageIds.get(icon.slice(4)) ?? '' };
      if (ref) out.icon = ref;
      return out;
    };

    const groupIds = new Map<string, string>();
    for (const g of doc.groups) {
      const key = `group:${g.attrs.id ?? g.attrs.name ?? ''}`;
      const item = items.get(key);
      if (!item || item.status === 'invalid') continue;
      const name = (g.attrs.name ?? '').trim();
      const appearance = appearanceOf(g.appearance);
      const existing = this.world.groups.find((x) => x.name.toLowerCase() === name.toLowerCase() || x.id === g.attrs.id);
      const action = item.status === 'conflict' ? decide(key) : 'copy';
      if (existing && action === 'skip') {
        groupIds.set(g.attrs.id ?? '', existing.id);
        result.groups.skipped++;
      } else if (existing && action === 'replace') {
        this.engine.setServerGroupAppearance(existing.id, appearance, now);
        groupIds.set(g.attrs.id ?? '', existing.id);
        result.groups.replaced++;
      } else {
        const finalName = existing ? this.unique(name, (n) => this.world.groups.some((x) => x.name.toLowerCase() === n.toLowerCase())) : name;
        const id = this.engine.createServerGroup(finalName, appearance.color, now);
        if (appearance.icon) this.engine.setServerGroupAppearance(id, appearance, now);
        groupIds.set(g.attrs.id ?? '', id);
        if (existing) result.groups.copied++;
        else result.groups.created++;
      }
    }

    const serverIds = new Map<string, string>();
    for (const s of doc.servers) {
      const key = `server:${s.attrs.id ?? s.attrs.name ?? ''}`;
      const item = items.get(key);
      if (!item || item.status === 'invalid') {
        result.servers.skipped++;
        continue;
      }
      const name = (s.attrs.name ?? '').trim();
      // Imported host keys and certificates are kept (TOFU checks them again on the first real access).
      const host = (s.attrs.host ?? '').trim().toLowerCase();
      for (const a of s.accesses) {
        const key = a.attrs['host-key'] ?? a.attrs.certificate;
        if (key && a.attrs.port) this.world.knownHosts[`${host}:${a.attrs.port}`] ??= key;
        const t = a.tunnel?.attrs;
        if (t?.['host-key'] && t.host) this.world.knownHosts[`${t.host.trim().toLowerCase()}:${t.port ?? '22'}`] ??= t['host-key'];
      }
      const missing: AccessKind[] = [];
      // `as`: the kinds of a valid server are known (`serverIssue`).
      const accesses = s.accesses.map((a) => this.accessInput(a, password, () => missing.push((a.attrs.kind ?? 'local') as AccessKind)));
      const groupId = s.attrs.group ? (groupIds.get(s.attrs.group) ?? null) : null;
      const existing = this.world.servers.find((x) => x.name.toLowerCase() === name.toLowerCase() || x.id === s.attrs.id);
      const action = item.status === 'conflict' ? decide(key) : 'copy';
      if (existing && action === 'skip') {
        serverIds.set(s.attrs.id ?? '', existing.id);
        result.servers.skipped++;
        continue;
      }
      let id: string;
      if (existing && action === 'replace') {
        // Accesses the XML lacks but its tasks use stay (an access in use cannot go).
        const kept = existing.accessConfigs.filter((c) => !accesses.some((a) => a.kind === c.kind) && this.world.plans.some((p) => p.resource.serverId === existing.id && p.source.access === c.kind));
        const input: ServerInputDto = { name: existing.name, host: (s.attrs.host ?? '').trim(), accesses: [...accesses, ...kept.map(configToInput)], groupId };
        this.engine.updateServer(existing.id, input, now);
        id = existing.id;
        result.servers.replaced++;
      } else {
        const finalName = existing ? this.unique(name, (n) => this.world.servers.some((x) => x.name.toLowerCase() === n.toLowerCase())) : name;
        id = this.engine.registerServer({ name: finalName, host: (s.attrs.host ?? '').trim(), accesses, groupId }, now);
        if (existing) result.servers.copied++;
        else result.servers.created++;
      }
      const appearance = appearanceOf(s.appearance);
      if (appearance.color || appearance.icon) this.engine.setServerAppearance(id, appearance, now);
      serverIds.set(s.attrs.id ?? '', id);
      for (const access of missing) result.missingSecrets.push({ server: this.world.servers.find((x) => x.id === id)?.name ?? name, access });
    }

    for (const t of doc.tasks) {
      const key = `task:${t.attrs.id ?? t.attrs.name ?? ''}`;
      const item = items.get(key);
      const serverId = serverIds.get(t.attrs.server ?? '');
      const source = this.sourceOf(t);
      const schedule = this.scheduleOf(t.schedule);
      if (!item || item.status === 'invalid' || !serverId || typeof source === 'string' || typeof schedule === 'string') {
        result.tasks.skipped++;
        continue;
      }
      const name = (t.attrs.name ?? '').trim();
      const o = t.options;
      const options = {
        method: o.compression === 'zstd' ? ('zstd' as const) : ('deflate' as const),
        compressionLevel: Number(o.level ?? 6),
        timeoutMinutes: Math.max(1, Math.round(Number(o['run-timeout-s'] ?? 3600) / 60)),
        retries: Number(o.retries ?? 2),
      };
      const retention = this.retentionOf(t);
      const existing = this.world.plans.find((p) => p.resource.serverId === serverId && p.name.toLowerCase() === name.toLowerCase());
      const action = existing ? (item.status === 'conflict' ? decide(key) : 'copy') : 'copy';
      if (existing && action === 'skip') {
        result.tasks.skipped++;
      } else if (existing && action === 'replace') {
        this.engine.updatePlan(existing.resource.id, { name: existing.name, schedule, retention, options, enabled: existing.resource.enabled }, now);
        result.tasks.replaced++;
      } else {
        const finalName = existing ? this.unique(name, (n) => this.world.plans.some((p) => p.resource.serverId === serverId && p.name.toLowerCase() === n.toLowerCase())) : name;
        // Imported tasks start paused: nothing copies before the accesses are reviewed.
        this.engine.createPlan({ name: finalName, serverId, source, schedule, retention, options, enabled: false }, now);
        result.pausedTasks++;
        if (existing) result.tasks.copied++;
        else result.tasks.created++;
      }
    }

    if (doc.settings && decide('settings') === 'replace') {
      const webhook = doc.settings.webhook && password ? unseal(password, doc.settings.webhook.value) : null;
      const patch = settingsFromXml(doc.settings, serverIds, this.world.settings.notifications?.webhook ?? null);
      this.engine.updateSettings(patch, now);
      if (webhook) this.setWebhook(webhook, now);
      result.settings = true;
    }

    this.engine.journal({
      at: now,
      category: 'config',
      level: 'info',
      message: `Configuración importada: ${result.groups.created + result.groups.copied} grupos, ${result.servers.created + result.servers.copied} servidores y ${result.tasks.created + result.tasks.copied} tareas (en pausa)`,
    });
    this.engine.invalidated.emit({ keys: [['schematic'], ['servers'], ['serverGroups'], ['plans'], ['activity'], ['settings']] });
    return result;
  }
}

/** A stored access as form input (keeps its stored secret: no password travels). */
function configToInput(c: MockWorld['servers'][number]['accessConfigs'][number]): AccessInputDto {
  if (c.kind === 'local') return c.folder ? { kind: 'local', folder: c.folder } : { kind: 'local' };
  const shared = 'loginFrom' in c && c.loginFrom ? { loginFrom: c.loginFrom } : {};
  if (c.kind === 'mysql' || c.kind === 'postgres') return { kind: c.kind, port: c.port, user: c.user, tls: c.tls, ...shared };
  if (c.kind === 'ftp') return { kind: 'ftp', port: c.port, user: c.user, security: c.security, ...shared };
  if (c.kind === 'docker') {
    if (c.via !== 'ssh') return { kind: 'docker', via: c.via, socket: c.socket, monitoring: c.monitoring };
    const ssh = { kind: 'docker' as const, via: 'ssh' as const, socket: c.socket, monitoring: c.monitoring, port: c.port ?? 22, user: c.user ?? 'root' };
    return c.auth === 'key' ? { ...ssh, auth: 'key', privateKeyPath: c.privateKeyPath ?? '' } : { ...ssh, auth: 'password' };
  }
  if (c.kind === 'mongo') return { kind: 'mongo', port: c.port, user: c.user, tls: c.tls, authSource: c.authSource };
  if (c.kind === 'redis') return { kind: 'redis', port: c.port, ...(c.user ? { user: c.user } : {}), copy: c.copy };
  return c.auth === 'key' ? { kind: 'sftp', port: c.port, user: c.user, auth: 'key', privateKeyPath: c.privateKeyPath ?? '' } : { kind: 'sftp', port: c.port, user: c.user, auth: 'password' };
}
