import { describe, expect, it } from 'vitest';
import type { AppNotificationPayload } from '../contracts-ops';
import { buildConfigXml, parseConfigXml, type XmlConfig } from './config-xml';
import { MockEngine } from './engine';
import { MockOps, redactWebhook } from './ops';
import { createRandom } from './random';
import { buildBaseWorld, buildEmptyWorld } from './scenario';
import type { MockWorld } from './world';

const T0 = Date.parse('2026-11-26T12:00:00Z');
const ALL = { all: true, groupIds: [], serverIds: [], planIds: [], settings: true };
const PASSWORD = 'correct horse battery';

function setup(world: MockWorld = buildBaseWorld(T0)) {
  const engine = new MockEngine(world, { random: createRandom(1), autoEveryMs: 0, minRunMs: 10_000, maxRunMs: 10_000 }, T0);
  const ops = new MockOps(world, engine);
  const notifications: AppNotificationPayload[] = [];
  engine.appNotification.on((n) => notifications.push(n));
  return { world, engine, ops, notifications };
}

function code(fn: () => unknown): string {
  try {
    fn();
  } catch (e) {
    return e instanceof Error ? e.message : String(e);
  }
  return 'no error';
}

const byJson = (a: unknown, b: unknown) => JSON.stringify(a).localeCompare(JSON.stringify(b));

/** A document without ids nor the paused state: what must survive a round trip. */
function shape(doc: XmlConfig) {
  const serverName = new Map(doc.servers.map((s) => [s.attrs.id, s.attrs.name]));
  const groupName = new Map(doc.groups.map((g) => [g.attrs.id, g.attrs.name]));
  const strip = ({ id: _id, server: _server, group: _group, enabled: _enabled, ...rest }: Record<string, string>) => rest;
  return {
    groups: doc.groups.map((g) => ({ ...strip(g.attrs), appearance: g.appearance })).sort(byJson),
    servers: doc.servers
      .map((s) => ({
        ...strip(s.attrs),
        group: s.attrs.group ? groupName.get(s.attrs.group) : undefined,
        accesses: s.accesses.map((a) => ({ attrs: a.attrs, secrets: a.secrets.map((x) => x.ref), tunnel: a.tunnel?.attrs ?? null })),
      }))
      .sort(byJson),
    tasks: doc.tasks
      .map((t) => ({ ...strip(t.attrs), server: serverName.get(t.attrs.server), source: t.source, schedule: t.schedule, retention: t.retention, gfs: t.gfs, options: t.options }))
      .sort(byJson),
    settings: doc.settings && { attrs: doc.settings.attrs, notifications: doc.settings.notifications, verification: doc.settings.verification },
  };
}

describe('configuration XML (mock)', () => {
  it('round-trips a whole configuration into an empty Arka, secrets included', () => {
    const a = setup();
    const exported = a.ops.exportConfig({ selection: ALL, secrets: { mode: 'encrypt', password: PASSWORD } }, T0);
    expect(exported.counts.servers).toBe(a.world.servers.length);
    expect(exported.counts.tasks).toBe(a.world.plans.length);
    const xml = (globalThis as { __arkaLastExport?: string }).__arkaLastExport ?? '';
    expect(xml).toContain('xmlns="https://github.com/josAlba/Arka/config/1"');

    const b = setup(buildEmptyWorld(T0));
    const preview = b.ops.previewImport(xml, PASSWORD);
    // Only the settings exist already (an empty Arka has its defaults).
    expect(preview.items.filter((i) => i.status === 'conflict').map((i) => i.key)).toEqual(['settings']);
    expect(preview.counts.invalid).toBe(0);
    const result = b.ops.importConfig({ xml, password: PASSWORD, decisions: [{ key: 'settings', action: 'replace' }], defaultAction: 'skip' }, T0);
    expect(result.settings).toBe(true);
    expect(result.servers.created).toBe(a.world.servers.length);
    expect(result.tasks.created).toBe(a.world.plans.length);
    expect(result.pausedTasks).toBe(a.world.plans.length);
    expect(b.world.plans.every((p) => !p.resource.enabled)).toBe(true);
    expect(result.missingSecrets).toEqual([]);

    const again = buildConfigXml(b.world, ALL, { mode: 'encrypt', password: PASSWORD }, T0).xml;
    expect(shape(parseConfigXml(again))).toEqual(shape(parseConfigXml(xml)));
  });

  it('without secrets the accesses are imported without their password', () => {
    const a = setup();
    a.ops.exportConfig({ selection: ALL, secrets: { mode: 'exclude' } }, T0);
    const xml = (globalThis as { __arkaLastExport?: string }).__arkaLastExport ?? '';
    expect(xml).not.toContain('<secret');
    const b = setup(buildEmptyWorld(T0));
    expect(b.ops.previewImport(xml, null).needsPassword).toBe(false);
    const result = b.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'skip' }, T0);
    expect(result.missingSecrets.length).toBeGreaterThan(0);
  });

  it('asks for the password, refuses a wrong one and needs it to import', () => {
    const a = setup();
    a.ops.exportConfig({ selection: ALL, secrets: { mode: 'encrypt', password: PASSWORD } }, T0);
    const xml = (globalThis as { __arkaLastExport?: string }).__arkaLastExport ?? '';
    const b = setup(buildEmptyWorld(T0));
    const locked = b.ops.previewImport(xml, null);
    expect(locked.encrypted).toBe(true);
    expect(locked.needsPassword).toBe(true);
    expect(code(() => b.ops.previewImport(xml, 'wrong password'))).toBe('wrong_password');
    expect(code(() => b.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'skip' }, T0))).toBe('password_required');
    expect(code(() => b.ops.importConfig({ xml, password: 'nope-nope', decisions: [], defaultAction: 'skip' }, T0))).toBe('wrong_password');
    expect(b.world.servers).toHaveLength(0);
  });

  it('refuses tampered files: DTD and entities (XXE), size, future versions and foreign roots', () => {
    const { ops } = setup(buildEmptyWorld(T0));
    const xxe = '<?xml version="1.0"?><!DOCTYPE a [<!ENTITY x SYSTEM "file:///etc/passwd">]><arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1">&x;</arka-config>';
    expect(code(() => ops.previewImport(xxe, null))).toBe('config_malformed');
    const bomb = '<!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;">]><arka-config version="1"/>';
    expect(code(() => ops.previewImport(bomb, null))).toBe('config_malformed');
    expect(code(() => ops.previewImport('<arka-config version="1"', null))).toBe('config_malformed');
    expect(code(() => ops.previewImport('<other xmlns="https://github.com/josAlba/Arka/config/1" version="1"/>', null))).toBe('config_malformed');
    expect(code(() => ops.previewImport('<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="2"/>', null))).toBe('config_unsupported_version');
    expect(code(() => ops.previewImport('<arka-config xmlns="urn:other" version="1"/>', null))).toBe('config_malformed');
    const huge = `<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1"><!--${'x'.repeat(20 * 1024 * 1024)}--></arka-config>`;
    expect(code(() => ops.previewImport(huge, null))).toBe('config_too_large');
  });

  it('applies the decisions of the conflicts: skip, replace and copy', () => {
    const a = setup();
    a.ops.exportConfig({ selection: { all: false, groupIds: [], serverIds: ['srv-web-01'], planIds: ['plan-shop'], settings: false }, secrets: { mode: 'exclude' } }, T0);
    const xml = (globalThis as { __arkaLastExport?: string }).__arkaLastExport ?? '';
    const preview = a.ops.previewImport(xml, null);
    const server = preview.items.find((i) => i.kind === 'server');
    const task = preview.items.find((i) => i.kind === 'task');
    expect(server?.status).toBe('conflict');
    expect(task?.status).toBe('conflict');
    const servers = a.world.servers.length;
    const plans = a.world.plans.length;

    const skipped = a.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'skip' }, T0);
    expect(skipped.servers.skipped).toBe(1);
    expect(a.world.servers).toHaveLength(servers);

    const copied = a.ops.importConfig({ xml, password: null, decisions: [{ key: server?.key ?? '', action: 'copy' }], defaultAction: 'skip' }, T0);
    expect(copied.servers.copied).toBe(1);
    expect(a.world.servers.some((s) => s.name === 'web-01 (2)')).toBe(true);
    expect(copied.tasks.created).toBe(1);
    expect(a.world.plans).toHaveLength(plans + 1);

    const replaced = a.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'replace' }, T0);
    expect(replaced.servers.replaced).toBe(1);
    expect(replaced.tasks.replaced).toBe(1);
  });

  it('marks invalid items and imports nothing at all when a step fails', () => {
    const b = setup(buildEmptyWorld(T0));
    const xml = `<?xml version="1.0"?>
<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1">
  <servers>
    <server id="s1" name="ok" host="10.0.0.1"><access kind="local"/></server>
    <server id="s2" name="bad" host="10.0.0.2"><access kind="mysql" port="99999" user="u"/></server>
  </servers>
  <tasks>
    <task id="t1" server="s1" name="files" enabled="true"><source kind="files" access="sftp" root="/var/www"/><schedule kind="manual"/><retention min-keep="1"/><options/></task>
  </tasks>
</arka-config>`;
    const preview = b.ops.previewImport(xml, null);
    expect(preview.items.find((i) => i.key === 'server:s2')?.status).toBe('invalid');
    expect(preview.items.find((i) => i.key === 'task:t1')?.reason).toContain('sftp');
    const result = b.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'skip' }, T0);
    expect(result.servers.created).toBe(1);
    expect(result.tasks.skipped).toBe(1);
  });

  it('reads a version 1 file written by hand', () => {
    const b = setup(buildEmptyWorld(T0));
    const xml = `<?xml version="1.0" encoding="UTF-8"?>
<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="1" exported-at="2026-11-26T21:00:00Z" app-version="0.1.0">
  <groups><group id="g" name="Producción" position="0"><appearance color="identity-4" icon="lib:building"/></group></groups>
  <servers>
    <server id="s" name="web-01" host="10.0.0.12" group="g">
      <access kind="mysql" port="3306" user="backup" tls="preferred"><tunnel host="bastion" port="22" user="jump" auth="password"/></access>
      <access kind="sftp" port="22" user="deploy" auth="privateKey" key-path="~/.ssh/id_ed25519" host-key="SHA256:Kx9"/>
      <access kind="ftp" port="21" user="web" security="explicitTls"/>
    </server>
  </servers>
  <tasks>
    <task id="t" server="s" name="shop (MySQL)" enabled="true" misfire="runOnce">
      <source kind="database" access="mysql" database="shop"><tables mode="all"/><exclude-data><table>logs</table></exclude-data></source>
      <schedule kind="cron" expression="15 3 * * *"/>
      <retention keep-last="7" min-keep="1"><gfs daily="7" weekly="4" monthly="6" yearly="1"/></retention>
      <options compression="deflate" level="6" retries="3" run-timeout-s="7200"/>
    </task>
  </tasks>
  <settings max-concurrent-runs="4" max-runs-per-server="1"/>
</arka-config>`;
    const result = b.ops.importConfig({ xml, password: null, decisions: [], defaultAction: 'replace' }, T0);
    expect(result).toMatchObject({ groups: { created: 1 }, servers: { created: 1 }, tasks: { created: 1 }, settings: true });
    const plan = b.world.plans[0];
    expect(plan?.retention).toEqual({ keepLast: 7, minKeep: 1, gfs: { daily: 7, weekly: 4, monthly: 6, yearly: 1 } });
    expect(plan?.options.timeoutMinutes).toBe(120);
    expect(b.world.servers[0]?.groupId).toBe(b.world.groups[0]?.id);
  });
});

describe('webhook, verification and RebuildCatalog (mock)', () => {
  it('stores the webhook redacted and tests it', () => {
    const { ops, world } = setup();
    ops.setWebhook('https://hooks.example.com/T000/B000/secret', T0);
    expect(world.settings.notifications?.webhook).toBe('https://hooks.example.com/…');
    expect(redactWebhook('nope')).toBe('…');
    expect(ops.testWebhook(null).ok).toBe(true);
    expect(ops.testWebhook('https://example.com/fail')).toMatchObject({ ok: false, status: 500 });
    expect(code(() => ops.setWebhook('ftp://x', T0))).toBe('invalid_input');
    ops.setWebhook(null, T0);
    expect(world.settings.notifications?.webhook).toBeNull();
  });

  it('notifies a failed copy only while its kind is on', () => {
    const { engine, world, notifications } = setup();
    engine.startRun('plan-www', 'manual', T0, { fail: true });
    for (let t = T0; t < T0 + 12_000; t += 100) engine.tick(t);
    expect(notifications.map((n) => n.kind)).toContain('runFailed');
    expect(notifications[0]?.target?.kind).toBe('run');
    if (world.settings.notifications) world.settings.notifications.runFailed = false;
    const before = notifications.length;
    engine.startRun('plan-www', 'manual', T0 + 20_000, { fail: true });
    for (let t = T0 + 20_000; t < T0 + 32_000; t += 100) engine.tick(t);
    expect(notifications.length).toBe(before);
  });

  it('verifies a version now and every version in a pass', () => {
    const { ops, world } = setup();
    const v = world.plans[0]?.versions.find((x) => x.status === 'available');
    expect(ops.verifyVersion(v?.id ?? '', T0).status).toMatch(/available|corrupt/);
    expect(ops.startVerification(T0)).toBe(true);
    expect(ops.startVerification(T0)).toBe(false);
    for (let i = 0; i < 400 && world.settings.verification?.running; i++) ops.tick(T0 + i * 100);
    expect(world.settings.verification?.running).toBe(false);
    expect(world.settings.verification?.checked).toBe(world.settings.verification?.total);
    expect(world.settings.verification?.lastPassAt).not.toBeNull();
  });

  it('rebuilds the registry once: the second preview has nothing to do', () => {
    const { ops } = setup();
    const preview = ops.previewRebuild();
    expect(preview.toAdd.length + preview.toMarkMissing.length).toBeGreaterThan(0);
    const result = ops.rebuild(T0);
    expect(result.added).toBe(preview.toAdd.length);
    expect(result.markedMissing).toBe(preview.toMarkMissing.length);
    const again = ops.previewRebuild();
    expect(again.toAdd).toEqual([]);
    expect(again.toMarkMissing).toEqual([]);
    expect(ops.rebuild(T0)).toEqual({ added: 0, markedMissing: 0, recovered: 0 });
  });
});
