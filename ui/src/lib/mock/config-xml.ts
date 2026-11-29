/**
 * The configuration XML of the mock (SDD §9.5, format version 1): written from the
 * in-memory world and read back with `DOMParser`. Safe reading as the backend does:
 * at most 20 MB, no DTD and no entities, root and namespace checked, newer versions
 * refused. Secrets: the mock has no real ones (only `hasSecret`), so an encrypted
 * export carries placeholders sealed with a hash of the password, and a wrong
 * password is detected the same way the real `age` identity would refuse it.
 */
import type { AccessConfigDto, AppearanceDto, IconRef, IdentityColor, PaletteColor, SettingsDto } from '../contracts';
import { THIS_MAC_DESTINATION } from '../contracts-destinations';
import { MAX_CONFIG_BYTES, type ConfigCountsDto, type ConfigSelectionDto, type SecretsModeDto } from '../contracts-ops';
import { EngineError } from './engine';
import type { MockGroup, MockPlan, MockServer, MockWorld } from './world';

export const CONFIG_NS = 'https://github.com/josAlba/Arka/config/1';
export const CONFIG_VERSION = 1;

// --- Parsed model (raw strings: the importer validates them) ------------------------------

export type Attrs = Record<string, string>;
export interface XmlSecret { ref: string; value: string }
export interface XmlTunnel { attrs: Attrs; secrets: XmlSecret[] }
export interface XmlAccess { attrs: Attrs; tunnel: XmlTunnel | null; secrets: XmlSecret[] }
export interface XmlGroup { attrs: Attrs; appearance: Attrs }
export interface XmlServer { attrs: Attrs; appearance: Attrs; tags: string[]; accesses: XmlAccess[] }
export interface XmlSource { attrs: Attrs; tablesMode: string; tables: string[]; excludeData: string[]; include: string[]; exclude: string[] }
export interface XmlTask { attrs: Attrs; source: XmlSource | null; schedule: Attrs; retention: Attrs; gfs: Attrs | null; options: Attrs }
export interface XmlSettings { attrs: Attrs; serverLimits: Attrs[]; notifications: Attrs; verification: Attrs; webhook: XmlSecret | null }
export interface XmlImage { attrs: Attrs; data: string }
export interface XmlConfig {
  version: number;
  exportedAt: string | null;
  appVersion: string | null;
  encryption: Attrs | null;
  groups: XmlGroup[];
  servers: XmlServer[];
  tasks: XmlTask[];
  settings: XmlSettings | null;
  images: XmlImage[];
}

// --- Mock sealing ------------------------------------------------------------------------

function fnv(text: string): string {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 16777619);
  return (h >>> 0).toString(16).padStart(8, '0');
}

const b64 = (text: string) => btoa(unescape(encodeURIComponent(text)));
const unb64 = (text: string) => decodeURIComponent(escape(atob(text)));

/** The sealed key of the header: proves the password without revealing it. */
export function sealedKey(password: string): string {
  return b64(`arka-mock-identity:${fnv(`identity:${password}`)}`);
}

export function seal(password: string, secret: string): string {
  return b64(`${fnv(`identity:${password}`)}:${secret}`);
}

/** The secret, or `null` when the password does not open it. */
export function unseal(password: string, sealed: string): string | null {
  try {
    const raw = unb64(sealed);
    const [tag, ...rest] = raw.split(':');
    return tag === fnv(`identity:${password}`) ? rest.join(':') : null;
  } catch {
    return null;
  }
}

export function passwordOpens(encryption: Attrs, password: string): boolean {
  return encryption.key === sealedKey(password);
}

// --- Writing -----------------------------------------------------------------------------

export function escapeXml(value: string): string {
  return value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&apos;');
}

class Writer {
  private readonly lines: string[] = [];
  private depth = 0;

  private attrs(attrs: Record<string, string | number | boolean | undefined | null>): string {
    return Object.entries(attrs)
      .filter(([, v]) => v !== undefined && v !== null && v !== '')
      .map(([k, v]) => ` ${k}="${escapeXml(String(v))}"`)
      .join('');
  }

  raw(line: string): void {
    this.lines.push(line);
  }

  empty(name: string, attrs: Record<string, string | number | boolean | undefined | null> = {}): void {
    this.lines.push(`${'  '.repeat(this.depth)}<${name}${this.attrs(attrs)}/>`);
  }

  text(name: string, attrs: Record<string, string | number | boolean | undefined | null>, text: string): void {
    this.lines.push(`${'  '.repeat(this.depth)}<${name}${this.attrs(attrs)}>${escapeXml(text)}</${name}>`);
  }

  open(name: string, attrs: Record<string, string | number | boolean | undefined | null> = {}): void {
    this.lines.push(`${'  '.repeat(this.depth)}<${name}${this.attrs(attrs)}>`);
    this.depth++;
  }

  close(name: string): void {
    this.depth--;
    this.lines.push(`${'  '.repeat(this.depth)}</${name}>`);
  }

  toString(): string {
    return `${this.lines.join('\n')}\n`;
  }
}

export function colorToXml(color: IdentityColor | undefined): string | undefined {
  if (!color) return undefined;
  return color.kind === 'palette' ? color.color : `hue:${color.hue}`;
}

export function colorFromXml(raw: string | undefined): IdentityColor | undefined | 'invalid' {
  if (!raw) return undefined;
  const hue = /^hue:(\d{1,3})$/.exec(raw);
  if (hue) {
    const n = Number(hue[1]);
    return n <= 360 ? { kind: 'custom', hue: n } : 'invalid';
  }
  const palette = /^identity-(\d{1,2})$/.exec(raw);
  // `as`: the regular expression and the range above prove it is `identity-1` … `identity-12`.
  if (palette && Number(palette[1]) >= 1 && Number(palette[1]) <= 12) return { kind: 'palette', color: raw as PaletteColor };
  return 'invalid';
}

function iconToXml(icon: IconRef | undefined, images: Map<string, string>): string | undefined {
  if (!icon) return undefined;
  if (icon.kind === 'library') return `lib:${icon.key}`;
  const key = images.get(icon.id);
  return key ? `img:${key}` : undefined;
}

/** Everything a selection brings: a task its server, a server its group (SDD §9.5). */
export function closeSelection(world: MockWorld, selection: ConfigSelectionDto): { groups: MockGroup[]; servers: MockServer[]; plans: MockPlan[] } {
  if (selection.all) return { groups: [...world.groups], servers: [...world.servers], plans: [...world.plans] };
  const plans = world.plans.filter((p) => selection.planIds.includes(p.resource.id));
  const serverIds = new Set<string>([...selection.serverIds, ...plans.map((p) => p.resource.serverId)]);
  const servers = world.servers.filter((s) => serverIds.has(s.id));
  const groupIds = new Set<string>([...selection.groupIds, ...servers.flatMap((s) => (s.groupId ? [s.groupId] : []))]);
  const groups = world.groups.filter((g) => groupIds.has(g.id));
  return { groups, servers, plans };
}

function secretRefs(access: AccessConfigDto): string[] {
  if (access.kind === 'local' || !access.hasSecret) return [];
  if (access.kind === 'sftp') return [access.auth === 'key' ? 'passphrase' : 'password'];
  return ['password'];
}

function writeAppearance(w: Writer, appearance: AppearanceDto | undefined, images: Map<string, string>): void {
  const color = colorToXml(appearance?.color);
  const icon = iconToXml(appearance?.icon, images);
  if (color || icon) w.empty('appearance', { color, icon });
}

export interface BuiltConfig {
  xml: string;
  counts: ConfigCountsDto;
}

/** Writes the selection as a configuration XML of version 1. */
export function buildConfigXml(world: MockWorld, selection: ConfigSelectionDto, secrets: SecretsModeDto, now: number): BuiltConfig {
  const { groups, servers, plans } = closeSelection(world, selection);
  const password = secrets.mode === 'encrypt' ? secrets.password : null;
  // Images referenced by the appearance, by their content key (the backend: SHA-256).
  const images = new Map<string, string>();
  const used = [...groups.map((g) => g.appearance.icon), ...servers.map((s) => s.appearance?.icon)];
  for (const icon of used) {
    if (icon?.kind === 'image' && world.images[icon.id]) images.set(icon.id, world.images[icon.id]?.key ?? icon.id);
  }
  // The mock world keeps the targets of the plans elsewhere: only the ones picked by hand count here.
  const destinationIds = new Set<string>(selection.destinationIds ?? []);
  destinationIds.delete(THIS_MAC_DESTINATION);
  let secretCount = 0;
  const w = new Writer();
  w.raw('<?xml version="1.0" encoding="UTF-8"?>');
  w.open('arka-config', { xmlns: CONFIG_NS, version: CONFIG_VERSION, 'exported-at': new Date(now).toISOString(), 'app-version': '0.1.0' });
  if (password) w.empty('encryption', { scheme: 'age-scrypt', key: sealedKey(password) });
  const secretsOf = (refs: string[], prefix = '') => {
    for (const ref of refs) {
      if (!password) continue;
      secretCount++;
      w.text('secret', { ref: `${prefix}${ref}`, encrypted: 'age' }, seal(password, `mock-${ref}`));
    }
  };
  w.open('groups');
  for (const g of groups) {
    w.open('group', { id: g.id, name: g.name, position: g.position });
    writeAppearance(w, g.appearance, images);
    w.close('group');
  }
  w.close('groups');
  w.open('servers');
  for (const s of servers) {
    w.open('server', { id: s.id, name: s.name, host: s.host, group: s.groupId });
    writeAppearance(w, s.appearance, images);
    for (const a of s.accessConfigs) {
      if (a.kind === 'local') {
        w.empty('access', {
          kind: 'local',
          folder: a.folder?.path,
          'volume-uuid': a.folder?.volume?.uuid,
          'volume-root': a.folder?.volume?.relativeRoot,
          'volume-label': a.folder?.volume?.label,
        });
        continue;
      }
      const common = { kind: a.kind, port: a.port, user: a.user };
      if (a.kind === 'mysql' || a.kind === 'postgres') {
        // A borrowed login is a reference (SDD §6.2): no password of its own.
        w.open('access', { ...common, tls: a.tls, credentials: a.loginFrom });
        if (!a.loginFrom) secretsOf(secretRefs(a));
        if (a.tunnel) {
          const t = a.tunnel;
          const where = { via: t.via, ...(t.via === 'bastion' ? { host: t.host } : {}), 'db-host': t.via === 'server' && t.dbHost === '127.0.0.1' ? undefined : t.dbHost };
          if (t.credentials === 'sftp') {
            w.open('tunnel', { ...where, credentials: 'sftp' });
          } else {
            w.open('tunnel', { ...where, port: t.port, user: t.user, auth: t.auth === 'key' ? 'privateKey' : 'password', 'key-path': t.privateKeyPath, 'host-key': t.hostKey });
            secretsOf([t.auth === 'key' ? 'passphrase' : 'password'], 'tunnel-');
          }
          w.close('tunnel');
        }
        w.close('access');
      } else if (a.kind === 'sftp') {
        w.open('access', { ...common, auth: a.auth === 'key' ? 'privateKey' : 'password', 'key-path': a.privateKeyPath, 'host-key': a.hostKey });
        secretsOf(secretRefs(a));
        w.close('access');
      } else if (a.kind === 'ftp') {
        w.open('access', { ...common, security: a.security, certificate: a.certificate, credentials: a.loginFrom });
        if (!a.loginFrom) secretsOf(secretRefs(a));
        w.close('access');
      }
    }
    w.close('server');
  }
  w.close('servers');
  w.open('tasks');
  for (const p of plans) {
    w.open('task', { id: p.resource.id, server: p.resource.serverId, name: p.name, enabled: p.resource.enabled, misfire: 'runOnce' });
    const src = p.source;
    if (src.kind === 'database') {
      w.open('source', { kind: 'database', access: src.access, database: src.database });
      if (src.selection.all) w.empty('tables', { mode: 'all' });
      else {
        w.open('tables', { mode: 'only' });
        for (const t of src.selection.tables) w.text('table', {}, t);
        w.close('tables');
      }
      if (src.selection.structureOnly.length > 0) {
        w.open('exclude-data');
        for (const t of src.selection.structureOnly) w.text('table', {}, t);
        w.close('exclude-data');
      }
      w.close('source');
    } else {
      w.open('source', {
        kind: 'files',
        access: src.access,
        root: src.root,
        'follow-symlinks': src.followSymlinks,
        'preserve-metadata': src.preserveMetadata,
        // SDD §6.3.2: only when they differ from the defaults, like the backend.
        ...(src.respectArkaignore === false ? { 'respect-arkaignore': false } : {}),
        ...(src.respectGitignore === true ? { 'respect-gitignore': true } : {}),
      });
      for (const [tag, list] of [['include', src.include], ['exclude', src.exclude]] as const) {
        if (list.length === 0) continue;
        w.open(tag);
        for (const g of list) w.text('glob', {}, g);
        w.close(tag);
      }
      w.close('source');
    }
    const sch = p.schedule;
    w.empty('schedule', sch.kind === 'cron' ? { kind: 'cron', expression: sch.expression } : sch.kind === 'interval' ? { kind: 'interval', 'every-secs': sch.everyMinutes * 60 } : { kind: 'manual' });
    const r = p.retention;
    if (r.gfs) {
      w.open('retention', { 'keep-last': r.keepLast, 'keep-within-days': r.keepWithinDays, 'max-total-bytes': r.maxTotalBytes, 'min-keep': r.minKeep });
      w.empty('gfs', { daily: r.gfs.daily, weekly: r.gfs.weekly, monthly: r.gfs.monthly, yearly: r.gfs.yearly });
      w.close('retention');
    } else {
      w.empty('retention', { 'keep-last': r.keepLast, 'keep-within-days': r.keepWithinDays, 'max-total-bytes': r.maxTotalBytes, 'min-keep': r.minKeep });
    }
    const o = p.options;
    w.empty('options', { compression: o.method, level: o.compressionLevel, retries: o.retries, 'run-timeout-s': o.timeoutMinutes * 60 });
    w.close('task');
  }
  w.close('tasks');
  if (selection.settings) {
    const s = world.settings;
    w.open('settings', { 'max-concurrent-runs': s.maxConcurrentRuns, 'max-runs-per-server': s.perServerConcurrency, 'run-log-retention-days': s.runLogRetentionDays });
    for (const [server, limit] of Object.entries(s.serverConcurrency)) {
      if (servers.some((x) => x.id === server)) w.empty('server-limit', { server, limit });
    }
    const n = s.notifications;
    if (n) {
      w.empty('notifications', {
        'run-failed': n.runFailed,
        'restore-failed': n.restoreFailed,
        'low-space': n.lowSpace,
        'host-key-changed': n.hostKeyChanged,
        'verification-failed': n.verificationFailed,
        'run-succeeded': n.runSucceeded,
      });
      if (n.webhook && password) {
        secretCount++;
        w.open('webhook');
        w.text('secret', { ref: 'url', encrypted: 'age' }, seal(password, n.webhook));
        w.close('webhook');
      }
    }
    const v = s.verification;
    if (v) w.empty('verification', { enabled: v.enabled, 'every-days': v.everyDays, 'window-start-hour': v.windowStartHour, 'window-end-hour': v.windowEndHour });
    w.close('settings');
  }
  if (images.size > 0) {
    w.open('images');
    for (const [id, key] of images) {
      const url = world.images[id]?.url ?? '';
      const [, data = ''] = url.split(',');
      w.text('image', { sha256: key, mime: 'image/png' }, data);
    }
    w.close('images');
  }
  w.close('arka-config');
  return {
    xml: w.toString(),
    counts: { groups: groups.length, servers: servers.length, tasks: plans.length, destinations: destinationIds.size, images: images.size, secrets: secretCount, settings: selection.settings },
  };
}

// --- Reading -----------------------------------------------------------------------------

function attrsOf(el: Element | null | undefined): Attrs {
  const out: Attrs = {};
  if (!el) return out;
  for (const a of Array.from(el.attributes)) if (a.name !== 'xmlns') out[a.name] = a.value;
  return out;
}

const children = (el: Element | null | undefined, name: string): Element[] => (el ? Array.from(el.children).filter((c) => c.localName === name) : []);
const child = (el: Element | null | undefined, name: string): Element | null => children(el, name)[0] ?? null;
const texts = (el: Element | null | undefined, name: string): string[] => children(el, name).map((c) => c.textContent ?? '');
const secretsIn = (el: Element | null | undefined): XmlSecret[] => children(el, 'secret').map((s) => ({ ref: s.getAttribute('ref') ?? '', value: (s.textContent ?? '').trim() }));

/** Parses a configuration XML; throws `EngineError` with the code of SDD §9.5. */
export function parseConfigXml(xml: string): XmlConfig {
  if (new Blob([xml]).size > MAX_CONFIG_BYTES) throw new EngineError('config_too_large');
  // No DTD and no entity declarations, before the parser can expand anything (XXE).
  if (/<!DOCTYPE|<!ENTITY/i.test(xml)) throw new EngineError('config_malformed');
  const doc = new DOMParser().parseFromString(xml, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length > 0 || doc.doctype) throw new EngineError('config_malformed');
  const root = doc.documentElement;
  if (root.localName !== 'arka-config') throw new EngineError('config_malformed');
  const version = Number(root.getAttribute('version'));
  if (!Number.isInteger(version) || version < 1) throw new EngineError('config_malformed');
  if (version > CONFIG_VERSION) throw new EngineError('config_unsupported_version');
  if (root.namespaceURI !== CONFIG_NS) throw new EngineError('config_malformed');
  const settingsEl = child(root, 'settings');
  const webhook = child(settingsEl, 'webhook');
  return {
    version,
    exportedAt: root.getAttribute('exported-at'),
    appVersion: root.getAttribute('app-version'),
    encryption: child(root, 'encryption') ? attrsOf(child(root, 'encryption')) : null,
    groups: children(child(root, 'groups'), 'group').map((g) => ({ attrs: attrsOf(g), appearance: attrsOf(child(g, 'appearance')) })),
    servers: children(child(root, 'servers'), 'server').map((s) => ({
      attrs: attrsOf(s),
      appearance: attrsOf(child(s, 'appearance')),
      tags: texts(child(s, 'tags'), 'tag'),
      accesses: children(s, 'access').map((a) => {
        const t = child(a, 'tunnel');
        return { attrs: attrsOf(a), secrets: secretsIn(a), tunnel: t ? { attrs: attrsOf(t), secrets: secretsIn(t) } : null };
      }),
    })),
    tasks: children(child(root, 'tasks'), 'task').map((t) => {
      const src = child(t, 'source');
      const retention = child(t, 'retention');
      return {
        attrs: attrsOf(t),
        source: src
          ? {
              attrs: attrsOf(src),
              tablesMode: child(src, 'tables')?.getAttribute('mode') ?? 'all',
              tables: texts(child(src, 'tables'), 'table'),
              excludeData: texts(child(src, 'exclude-data'), 'table'),
              include: texts(child(src, 'include'), 'glob'),
              exclude: texts(child(src, 'exclude'), 'glob'),
            }
          : null,
        schedule: attrsOf(child(t, 'schedule')),
        retention: attrsOf(retention),
        gfs: child(retention, 'gfs') ? attrsOf(child(retention, 'gfs')) : null,
        options: attrsOf(child(t, 'options')),
      };
    }),
    settings: settingsEl
      ? {
          attrs: attrsOf(settingsEl),
          serverLimits: children(settingsEl, 'server-limit').map(attrsOf),
          notifications: attrsOf(child(settingsEl, 'notifications')),
          verification: attrsOf(child(settingsEl, 'verification')),
          webhook: secretsIn(webhook)[0] ?? null,
        }
      : null,
    images: children(child(root, 'images'), 'image').map((i) => ({ attrs: attrsOf(i), data: (i.textContent ?? '').trim() })),
  };
}

/** Settings patch of an XML (only what it carries). */
export function settingsFromXml(s: XmlSettings, serverIds: Map<string, string>, webhook: string | null): Partial<SettingsDto> {
  const num = (raw: string | undefined) => (raw !== undefined && /^\d+$/.test(raw) ? Number(raw) : undefined);
  const bool = (raw: string | undefined, fallback: boolean) => (raw === undefined ? fallback : raw === 'true');
  const out: Partial<SettingsDto> = {};
  const max = num(s.attrs['max-concurrent-runs']);
  if (max !== undefined) out.maxConcurrentRuns = max;
  const per = num(s.attrs['max-runs-per-server']);
  if (per !== undefined) out.perServerConcurrency = per;
  const days = num(s.attrs['run-log-retention-days']);
  if (days !== undefined) out.runLogRetentionDays = days;
  const limits: Record<string, number> = {};
  for (const l of s.serverLimits) {
    const id = serverIds.get(l.server ?? '');
    const limit = num(l.limit);
    if (id && limit !== undefined) limits[id] = limit;
  }
  if (Object.keys(limits).length > 0) out.serverConcurrency = limits;
  const n = s.notifications;
  if (Object.keys(n).length > 0) {
    out.notifications = {
      runFailed: bool(n['run-failed'], true),
      restoreFailed: bool(n['restore-failed'], true),
      lowSpace: bool(n['low-space'], true),
      hostKeyChanged: bool(n['host-key-changed'], true),
      verificationFailed: bool(n['verification-failed'], true),
      runSucceeded: bool(n['run-succeeded'], false),
      webhook,
    };
  }
  return out;
}
