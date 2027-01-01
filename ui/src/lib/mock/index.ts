/**
 * Mock implementation of `Backend` (the browser build, without Tauri).
 * A 10 Hz driver ticks the simulation engine and emits `run://progress`.
 */
import { platformWording } from '@/lib/platform';
import type { Backend, BackendCapabilities } from '../ipc';
import type { NotificationTargetDto } from '../contracts-ops';
import { MockEngine, type EngineOptions } from './engine';
import { MockRestores } from './restore';
import { MockVersionIndex } from './version-index';
import { MockExplorer, type SqlLoader } from './explorer';
import { MockOps } from './ops';
import { MockContainers } from './containers';
import { MockGit } from './git';
import { MockAlerts } from './alerts';
import { MockFiles } from './files';
import { MockTray } from './tray';
import { MockUpdates, createMockUpdates, type MockUpdateScenario } from './updates';
import { BackendError } from '../errors';
import { MOCK_SNAPSHOT_SECRET, MockDestinations } from './destinations';
import { buildConfigXml } from './config-xml';
import { MockDaily } from './daily';
import { MockDrill } from './drill';
import { MockTerminal } from './terminal';
import { createRandom } from './random';
import { buildBaseWorld, buildEmptyWorld, buildStressWorld } from './scenario';
import { addNewSources, mockDockerVolumes } from './new-sources';
import { createMockUiPrefs } from './uiPrefs';
import { createMockBandwidth } from './bandwidth';
import { createMockStats } from './stats';

export interface MockBackendOptions {
  stress?: boolean;
  empty?: boolean;
  /** `?showcase=1`: the base story plus the group "Tienda online" (identity captures). */
  showcase?: boolean;
  /** `?loginItem=blocked`: the login item cannot be read (a managed system). */
  loginItemBlocked?: boolean;
  /** A laptop on battery: scheduled copies wait and "Copiar ahora" asks (SDD §10.12–§10.14). */
  battery?: boolean;
  /** `?recovery=1`: a pen drive with an encrypted Arka repository is plugged in (SDD §16.2). */
  recovery?: boolean;
  /** `?calm=1`: the base story with everything up to date (no copy running, no alerts). */
  calm?: boolean;
  /** `?paused=1`: the scheduled copies start paused for two hours. */
  paused?: boolean;
  /** `?update=1`: a newer Arka; `?update=error`: GitHub does not answer (SDD §16.3). */
  update?: MockUpdateScenario;
  /** `?localServer=1`: a server "Este Mac" with local access (removable sources, SDD §6.3.1). */
  localServer?: boolean;
  /** `?newSources=1`: a server with MongoDB, Redis and Docker volumes, and a task of each. */
  newSources?: boolean;
  seed?: number | undefined;
  /** Start the 10 Hz driver (tests drive the engine by hand). */
  autoStart?: boolean;
  engine?: Partial<Omit<EngineOptions, 'random'>>;
  /** sql.js for the data explorer (tests load it from disk). */
  sqlLoader?: SqlLoader;
}

export interface MockBackend extends Backend {
  readonly engine: MockEngine;
  /** Restores (SDD §14.9); `tick` is driven with the engine's. */
  readonly restores: MockRestores;
  /** The version index (SDD §12.3): report, tree, search, comparison and export. */
  readonly versionIndex: MockVersionIndex;
  /** The data explorer (SDD §14.13): sql.js in the browser; `tick` is driven with the engine's. */
  readonly explorer: MockExplorer;
  /** Webhook, verification, RebuildCatalog and the configuration XML. */
  readonly ops: MockOps;
  /** The Containers tab (ADR-010): inventory, groups, pause and telemetry. */
  readonly containers: MockContainers;
  /** The server file explorer (SDD §14.12): trees, editor, queue. */
  readonly files: MockFiles;
  /** Git on the servers (SDD §14.10): repositories, history and operations. */
  readonly git: MockGit;
  /** The terminal (SDD §14.11): a fake shell per session. */
  readonly terminal: MockTerminal;
  /** Space watch and alerts (SDD §10.9, §10.10): the space watch and the notification centre. */
  readonly alerts: MockAlerts;
  /** Arka in the background (SDD §14.15): the quick panel and the pause. */
  readonly tray: MockTray;
  /** Automatic updates (SDD §16.3). */
  readonly updates: MockUpdates;
  /** The destinations (SDD §6.11): volumes, copies and the synchronizer. */
  readonly destinations: MockDestinations;
  readonly daily: MockDaily;
  /** Restore drills (SDD §10.11). */
  readonly drill: MockDrill;
  stop(): void;
}

const TICK_MS = 100;

/** `?calm=1`: every server online and every task up to date (the "all good" captures). */
function calmDown(world: ReturnType<typeof buildBaseWorld>, now: number): void {
  for (const s of world.servers) {
    s.health = 'online';
    delete s.offlineSince;
  }
  for (const p of world.plans) {
    p.quotaExceeded = false;
    p.versions = p.versions.map((v) => (v.status === 'corrupt' || v.status === 'missing' ? { ...v, status: 'available' } : v));
    if (p.resource.lastRun) p.resource.lastRun = { ...p.resource.lastRun, outcome: 'succeeded', at: new Date(now - 3_600_000).toISOString() };
  }
}

/** The screen of the main window where a target opens (the panel in the browser). */
function mainRoute(target: NotificationTargetDto | undefined): string {
  switch (target?.kind) {
    case 'alert':
    case 'alerts':
      return 'notifications';
    case 'settings':
    case 'updates':
      return 'settings';
    case 'run':
    case 'version':
      return 'catalog';
    case 'restore':
      return 'restore';
    case 'server':
      return 'servers';
    default:
      return 'schematic';
  }
}

/** The mock simulates everything except the Finder (it runs in a browser). */
export const MOCK_CAPABILITIES: BackendCapabilities = {
  revealInFinder: false,
  testUnsavedAccess: true,
  notifications: true,
  serverConcurrencyOverrides: true,
  runLogRetention: true,
};

function delay<T>(ms: number, value: () => T): Promise<T> {
  return new Promise((resolve, reject) => {
    setTimeout(() => {
      try {
        resolve(value());
      } catch (error) {
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    }, ms);
  });
}

export function createMockBackend(options: MockBackendOptions = {}): MockBackend {
  const now = Date.now();
  const random = createRandom(options.seed ?? (options.stress ? 11 : 7));
  const world = options.empty ? buildEmptyWorld() : options.stress ? buildStressWorld(now) : buildBaseWorld(now, 7, 90, options.showcase === true);
  if (options.calm) calmDown(world, now);
  if (options.localServer) {
    world.servers.push({
      id: 'srv-this-mac',
      name: platformWording('Este Mac'),
      host: 'localhost',
      health: 'online',
      latencyMs: 0,
      accesses: ['local'],
      accessConfigs: [{ kind: 'local' }],
      versions: {},
    });
  }
  if (options.newSources) addNewSources(world, now);
  const engine = new MockEngine(
    world,
    {
      random,
      ...(options.stress ? { maxConcurrent: 5, saturate: true, autoEveryMs: 1_000 } : {}),
      ...(options.empty || options.calm ? { autoEveryMs: 0 } : {}),
      ...options.engine,
    },
    now,
  );

  // A living start: web-01/shop is already compressing-bound when the app opens.
  if (!options.empty && !options.stress && !options.calm) {
    engine.startRun('plan-shop', 'scheduled', now, { fraction: 0.31, fail: false });
    if (options.showcase) engine.startRun('plan-analytics', 'scheduled', now, { fraction: 0.55, fail: false });
  }

  const restores = new MockRestores(world, engine, options.seed ?? 7, now);
  const versionIndex = new MockVersionIndex(world, engine);
  const explorer = new MockExplorer(world, versionIndex, options.sqlLoader);
  const ops = new MockOps(world, engine);
  // Before the first read: it adds the Docker accesses of the story to the world.
  const containers = new MockContainers(world, (s) => engine.identityOf(s), engine.invalidated, now, options.seed ?? 7);
  if (!options.empty && !options.stress) containers.warmUp(now);
  // An action on a container waits for a running backup of its server (RF-32).
  containers.serverBusy = (serverId) => engine.listPlans(Date.now()).some((p) => p.serverId === serverId && p.activeRunId !== undefined);
  const terminal = new MockTerminal(world);
  const files = new MockFiles(world, (keys) => engine.invalidated.emit({ keys }));
  const git = new MockGit(world, (keys) => engine.invalidated.emit({ keys }));
  engine.restoringPlans = () => restores.restoringPlans();
  const alerts = new MockAlerts(
    world,
    (keys) => engine.invalidated.emit({ keys }),
    (n) => engine.appNotification.emit(n),
    () => {
      const local = engine.schematic(Date.now()).localNode;
      return { path: local.repositoryPath, total: local.totalBytes, free: local.freeBytes, mounted: local.mounted };
    },
    now,
    !options.empty && !options.stress && !options.calm,
  );
  engine.runState.on((e) => alerts.onRunState(e, Date.now()));
  const tray = new MockTray(engine, restores, alerts);
  const updates = new MockUpdates(options.update ?? 'none', () => engine.listPlans(Date.now()).some((p) => p.activeRunId !== undefined), now);
  if (options.paused) engine.pauseSchedule(new Date(Math.ceil((now + 2 * 3_600_000) / 3_600_000) * 3_600_000).toISOString(), now);
  if (options.loginItemBlocked) engine.loginItemError = 'El sistema no permite cambiar los elementos de inicio (perfil gestionado).';
  restores.spaceAt = (serverId, path) => alerts.freeAt(serverId, path);
  const destinations = new MockDestinations((keys) => engine.invalidated.emit({ keys }), now, !options.empty && !options.stress);
  const daily = new MockDaily(engine, (keys) => engine.invalidated.emit({ keys }), options.battery === true, (plans) => destinations.decoratePlans(plans));
  const allVersions = () => [...world.plans, ...world.deletedPlans].flatMap((p) => p.versions);
  const drill = new MockDrill(world, (keys) => engine.invalidated.emit({ keys }), now, !options.empty && !options.stress);
  drill.onFailed = (d, versionCreatedAt) =>
    alerts.raise(
      'drillFailed',
      'critical',
      'version',
      d.versionId,
      { planName: d.planName, serverName: d.serverName, planId: d.planId, versionId: d.versionId, versionCreatedAt, message: d.reason ?? '' },
      { planId: d.planId },
      Date.now(),
    );
  if (typeof window !== 'undefined') {
    // The e2e lock a version (its only readable copy is encrypted) to see a skipped drill.
    (window as unknown as { __arkaMockDrill?: unknown }).__arkaMockDrill = {
      lock: (versionId: string) => drill.locked.add(versionId),
      fail: (versionId: string) => drill.failing.add(versionId),
    };
  }
  // "Recuperar desde mis copias" (SDD §16.2): the snapshot of the KINGSTON pen drive is this
  // story as an Arka exported it (encrypted secrets), lazily built.
  destinations.snapshotXml = () => {
    const base = buildBaseWorld(now, 7, 90, false);
    return buildConfigXml(base, { all: true, groupIds: [], serverIds: [], planIds: [], settings: true }, { mode: 'encrypt', password: MOCK_SNAPSHOT_SECRET }, now).xml;
  };
  destinations.snapshotVersions = 12;
  if (options.recovery) destinations.plugRecoveryVolume();
  // The e2e plug and unplug volumes like a person with a pen drive (mock only).
  if (typeof window !== 'undefined') {
    (window as unknown as { __arkaMockVolumes?: unknown }).__arkaMockVolumes = {
      plug: (uuid: string) => destinations.plug(uuid, Date.now()),
      unplug: (uuid: string) => destinations.unplug(uuid, Date.now()),
    };
    // A version kept only in the encrypted pen drive (its Este Mac copy is gone).
    (window as unknown as { __arkaMockCrypto?: unknown }).__arkaMockCrypto = {
      loseFromThisMac: (versionId: string) => destinations.loseFromThisMac(versionId),
      /** The newest version of `planId` whose pen drive copy is delivered loses its Este Mac copy. */
      loseDeliveredFromThisMac: (planId: string) => {
        const all = allVersions();
        const decorated = destinations.decorateVersions({ items: all.filter((v) => v.planId === planId), total: 0, offset: 0 }, all).items;
        const v = decorated
          .filter((x) => x.status === 'available' && x.copies?.some((c) => c.encrypted && c.state === 'available'))
          .sort((a, b) => b.createdAt.localeCompare(a.createdAt))[0];
        if (v) destinations.loseFromThisMac(v.id);
        return v?.id ?? null;
      },
    };
  }
  let lastTick = now;

  let timer: ReturnType<typeof setInterval> | null = null;
  if (options.autoStart !== false) {
    timer = setInterval(() => {
      const t = Date.now();
      engine.tick(t);
      restores.tick(t, Math.max(0, Math.min(1_000, t - lastTick)));
      explorer.tick(t);
      ops.tick(t);
      containers.tick(t);
      files.tick(Math.max(0, Math.min(1_000, t - lastTick)));
      drill.tick(t);
      lastTick = t;
    }, TICK_MS);
  }

  const latency = engine.latencyMs;
  const uiPrefs = createMockUiPrefs((value) => delay(latency / 2, value));
  const NETWORK_KINDS = new Set(['sftp', 'ftp', 's3Compatible', 'webDav']);
  const bandwidth = createMockBandwidth((value) => delay(latency / 2, value), {
    destinations: async () =>
      destinations
        .list(allVersions(), engine.listPlans(Date.now()), engine.schematic(Date.now()).localNode)
        .map((d) => ({ id: d.id, name: d.name, network: NETWORK_KINDS.has(d.kind) })),
    servers: async () => engine.listServers().map((s) => ({ id: s.id, name: s.name, local: s.accesses.every((a) => a === 'local') })),
  });
  return {
    engine,
    restores,
    versionIndex,
    explorer,
    ops,
    containers,
    terminal,
    files,
    git,
    alerts,
    tray,
    updates,
    destinations,
    daily,
    drill,
    capabilities: MOCK_CAPABILITIES,
    stop: () => {
      if (timer) clearInterval(timer);
      timer = null;
    },
    getSchematic: () => delay(latency, () => destinations.decorateSchematic(engine.schematic(Date.now()), allVersions(), engine.listPlans(Date.now()))),
    getPlanDetail: (planId) =>
      delay(latency, () => {
        const detail = engine.planDetail(planId, Date.now());
        return { ...detail, versions: drill.decorate(detail.versions) };
      }),
    runPlanNow: (planId) => delay(latency, () => engine.startRun(planId, 'manual', Date.now())),
    cancelRun: (runId) => delay(latency, () => engine.cancelRun(runId, Date.now())),
    setPlanEnabled: (planId, enabled) => delay(latency, () => engine.setPlanEnabled(planId, enabled)),
    pinVersion: (versionId, pinned) => delay(latency, () => engine.pinVersion(versionId, pinned)),
    deleteVersion: (versionId) => delay(latency, () => engine.deleteVersion(versionId, Date.now())),
    revealInFinder: () => Promise.reject(new Error('unsupported')),

    listPlans: () => delay(latency, () => destinations.decoratePlans(engine.listPlans(Date.now()))),
    listDatabases: () => delay(latency, () => engine.listDatabases(Date.now())),
    createPlan: (input) =>
      delay(latency * 3, () => {
        const id = engine.createPlan(input, Date.now());
        destinations.setTargets(id, input.targets);
        return id;
      }),
    updatePlan: (planId, input) =>
      delay(latency * 2, () => {
        engine.updatePlan(planId, input, Date.now());
        destinations.setTargets(planId, input.targets);
      }),
    changeRetention: (planId, policy) => delay(latency, () => engine.changeRetention(planId, policy, Date.now())),
    duplicatePlan: (planId) => delay(latency, () => engine.duplicatePlan(planId, Date.now())),
    deletePlan: (planId) => delay(latency, () => engine.deletePlan(planId, Date.now())),

    listServers: () => delay(latency, () => engine.listServers()),
    getServer: (serverId) => delay(latency, () => engine.getServer(serverId)),
    registerServer: (input) => delay(latency * 3, () => engine.registerServer(input, Date.now())),
    updateServer: (serverId, input) => delay(latency * 2, () => engine.updateServer(serverId, input, Date.now())),
    removeServer: (serverId) => delay(latency, () => engine.removeServer(serverId, Date.now())),
    testAccess: (input) => {
      const { result, delayMs } = engine.testAccess(input);
      return delay(delayMs, () => result);
    },
    trustHostKey: (input) => delay(latency, () => engine.trustHostKey(input, Date.now())),
    listServerGroups: () => delay(latency, () => engine.listServerGroups(Date.now())),
    createServerGroup: (name, color) => delay(latency, () => engine.createServerGroup(name, color, Date.now())),
    renameServerGroup: (groupId, name) => delay(latency, () => engine.renameServerGroup(groupId, name, Date.now())),
    setServerGroupAppearance: (groupId, appearance) => delay(latency, () => engine.setServerGroupAppearance(groupId, appearance, Date.now())),
    setServerAppearance: (serverId, appearance) => delay(latency, () => engine.setServerAppearance(serverId, appearance, Date.now())),
    uploadImage: (bytes) => delay(latency * 3, () => engine.uploadImage(bytes, Date.now())),
    imageUrl: (imageId) => engine.imageUrl(imageId),
    reorderServerGroups: (groupIds) => delay(latency, () => engine.reorderServerGroups(groupIds, Date.now())),
    deleteServerGroup: (groupId) => delay(latency, () => engine.deleteServerGroup(groupId, Date.now())),
    moveServerToGroup: (serverId, groupId) => delay(latency, () => engine.moveServerToGroup(serverId, groupId, Date.now())),
    runServerGroupNow: (groupId) => delay(latency, () => engine.runServerGroupNow(groupId, Date.now())),
    setServerGroupPlansEnabled: (groupId, enabled) => delay(latency, () => engine.setServerGroupPlansEnabled(groupId, enabled)),
    browseSource: (req) => delay(latency * 4, () => engine.browse(req)),
    previewFileSelection: (req) => delay(latency * 2, () => engine.previewFileSelection(req)),

    previewSchedule: (schedule) => delay(latency / 2, () => engine.previewSchedule(schedule, Date.now())),
    previewRetention: (req) => delay(latency / 2, () => engine.previewRetention(req, Date.now())),

    listVersions: (filter, req) =>
      delay(latency, () => {
        const page = destinations.decorateVersions(engine.listVersions(filter, req), allVersions());
        return { ...page, items: drill.decorate(page.items) };
      }),
    listActivity: (filter, cursor, limit) => delay(latency, () => engine.listActivity(filter, cursor, limit)),
    listRunOutcomes: (filter) => delay(latency, () => engine.listRunOutcomes(filter)),
    getRunDetail: (runId) => delay(latency, () => engine.runDetail(runId, Date.now())),

    getSettings: () => delay(latency, () => engine.settings()),
    updateSettings: (patch) => delay(latency, () => engine.updateSettings(patch, Date.now())),
    getDiagnostics: () => delay(latency, () => engine.diagnostics(Date.now())),

    onRunProgress: (listener) => engine.progress.on(listener),
    onRunState: (listener) => engine.runState.on(listener),
    onServerHealth: (listener) => engine.health.on(listener),
    onRepositoryStatus: (listener) => engine.repository.on(listener),
    onReadModelInvalidated: (listener) => engine.invalidated.on(listener),

    getRestorePlan: (serverId, at) => delay(latency, () => restores.plan(serverId, at, Date.now())),
    getVersionContents: (versionId, dir) => delay(latency * 3, () => restores.contents(versionId, dir)),
    previewRestore: (req) => delay(latency * 4, () => restores.preview(req)),
    startRestore: (req) =>
      delay(latency * 2, () => {
        destinations.ensureReadable(
          req.items.map((i) => i.versionId),
          allVersions(),
        );
        return restores.start(req, Date.now());
      }),
    cancelRestore: (restoreId) => delay(latency, () => restores.cancel(restoreId, Date.now())),
    listRestores: (filter, req) => delay(latency, () => restores.list(filter, req)),
    getRestoreDetail: (restoreId) => delay(latency, () => restores.detail(restoreId, Date.now())),
    onRestoreProgress: (listener) => restores.progress.on(listener),
    onRestoreState: (listener) => restores.state.on(listener),

    getVersionReport: (versionId) => delay(latency * 2, () => versionIndex.report(versionId, Date.now())),
    listVersionFiles: (versionId, dir) => delay(latency * 2, () => versionIndex.files(versionId, dir)),
    searchFiles: (req) => delay(latency * 3, () => versionIndex.search(req)),
    compareVersions: (req) => delay(latency * 2, () => versionIndex.compare(req)),
    exportVersionReport: (versionId) => delay(latency * 2, () => versionIndex.exportHtml(versionId, Date.now())),

    previewDataExplorer: (versionId) => delay(latency * 2, () => explorer.preview(versionId, Date.now())),
    openDataExplorer: (req) =>
      delay(latency * 2, () => {
        destinations.ensureReadable([req.versionId], allVersions());
        return explorer.open(req, Date.now());
      }),
    getDataExplorer: (explorerId) => delay(latency, () => explorer.get(explorerId)),
    browseExplorerTable: (req) => delay(latency, () => explorer.browse(req)),
    getExplorerCell: (req) => delay(latency, () => explorer.cell(req)),
    runExplorerQuery: (req) => explorer.run(req, latency * 3),
    stopExplorerQuery: (explorerId, queryId) => delay(latency / 2, () => explorer.stop(explorerId, queryId)),
    exportExplorerResult: (req) => delay(latency * 2, () => explorer.export(req)),
    closeDataExplorer: (explorerId) => delay(latency, () => explorer.close(explorerId)),
    onExplorerProgress: (listener) => explorer.progress.on(listener),

    // Git on the servers (SDD §14.10).
    listGitRepositories: (serverId) => delay(latency, () => git.list(serverId)),
    detectGitRepositories: (serverId) => delay(latency * 6, () => git.detect(serverId)),
    addGitRepository: (serverId, path, access) => delay(latency * 2, () => git.add(serverId, path, access)),
    removeGitRepository: (repoId) => delay(latency, () => git.remove(repoId)),
    probeExecCapability: (serverId, access) => delay(latency * 2, () => git.probe(serverId, access)),
    getGitStatus: (repoId) => delay(latency * 2, () => git.status(repoId)),
    getGitGraph: (repoId, skip, limit) => delay(latency * 2, () => git.graph(repoId, skip, limit)),
    getGitCommit: (repoId, commit) => delay(latency, () => git.commit(repoId, commit)),
    previewGitOperation: (repoId, operation) => delay(latency * 2, () => git.preview(repoId, operation)),
    runGitOperation: (repoId, operation, confirmation, safetyBackup) =>
      delay(0, () => git.begin(repoId, operation, confirmation, safetyBackup)).then((settle) =>
        delay(operation.kind === 'fetch' || operation.kind === 'pull' ? latency * 8 : latency * 4, settle),
      ),

    // Server file explorer (SDD §14.12).
    getFileExplorer: (serverId) => delay(latency, () => files.explorer(serverId)),
    listRemoteDir: (req) => delay(latency, () => files.list(req)),
    createRemoteFolder: (req) => delay(latency, () => files.createFolder(req)),
    renameRemotePath: (req) => delay(latency, () => files.rename(req)),
    previewDelete: (req) => delay(latency, () => files.previewDelete(req)),
    deleteRemotePaths: (req) => delay(latency, () => files.delete(req)),
    openTextFile: (req) => delay(latency, () => files.open(req)),
    saveTextFile: (req) => delay(latency, () => files.save(req)),
    writeIgnoreFile: (req) => delay(latency, () => files.writeIgnore(req)),
    previewUpload: (req) => delay(latency, () => files.previewUpload(req)),
    enqueueUpload: (req) => delay(latency, () => files.enqueueUpload(req)),
    pickDownloadFolder: () => delay(latency, () => '/Users/demo/Descargas'),
    pickPrivateKey: () => delay(latency, () => '/Users/demo/.ssh/id_ed25519'),
    pickUploadFiles: () => delay(latency, () => ['/Users/demo/Escritorio/informe.pdf']),
    enqueueDownload: (req) => delay(latency, () => files.enqueueDownload(req)),
    listTransfers: () => delay(latency / 2, () => files.list_transfers()),
    cancelTransfer: (id) => delay(latency / 2, () => void files.cancel(id)),
    retryTransfer: (id) => delay(latency / 2, () => files.retry(id)),
    clearTransfers: () => delay(latency / 2, () => files.clear()),
    getFileVersions: (req) => delay(latency * 2, () => files.versions(req)),
    readVersionFile: (req) => delay(latency * 2, () => files.readVersion(req, files.serverOfVersion(req.versionId))),
    onTransfers: (listener) => files.transfers.on(listener),

    // Containers (ADR-010).
    getContainerMap: () => delay(latency, () => containers.map(Date.now())),
    previewGroupMembership: (groupId, selectors) => delay(latency, () => containers.preview(groupId, selectors)),
    getContainerDetail: (serverId, containerId) => delay(latency, () => containers.detail(serverId, containerId)),
    createContainerGroup: (name, color, icon) => delay(latency, () => containers.createGroup(name, color, icon)),
    renameContainerGroup: (groupId, name) => delay(latency, () => containers.renameGroup(groupId, name)),
    changeContainerGroupAppearance: (groupId, color, icon) => delay(latency, () => containers.changeAppearance(groupId, color, icon)),
    reorderContainerGroups: (groupIds) => delay(latency, () => containers.reorder(groupIds)),
    setContainerGroupSelectors: (groupId, selectors) => delay(latency, () => containers.setSelectors(groupId, selectors)),
    moveContainerToGroup: (target, groupId) => delay(latency, () => containers.move(target, groupId)),
    deleteContainerGroup: (groupId) => delay(latency, () => containers.deleteGroup(groupId)),
    setContainerMonitoring: (serverId, mode) => delay(latency, () => containers.setMonitoring(serverId, mode)),
    setContainerMonitoringPaused: (paused) => delay(latency, () => containers.setPaused(paused)),
    setContainerWatch: (serverIds) => delay(0, () => containers.watch(serverIds)),
    getContainerMetrics: (serverId) => delay(latency, () => containers.history10(serverId)),
    onContainerMetrics: (listener) => containers.metrics.on(listener),
    onContainerConnection: (listener) => containers.connection.on(listener),
    runContainerAction: (serverId, containerId, action, confirmation) => containers.runAction(serverId, containerId, action, confirmation),
    openContainerLogs: (serverId, containerId, options, onChunk, onEnd) => containers.openLogs(serverId, containerId, options, onChunk, onEnd),
    getContainerMetricsHistory: (serverId, name, range) => delay(latency * 2, () => containers.metricsHistory(serverId, name, range)),
    listContainerDatabases: (serverId, name, engine, user, password) =>
      delay(latency * 4, () => containers.listDatabases(serverId, name, engine, user, password)),
    setContainerDbCredentials: (serverId, name, user, password) => delay(latency, () => containers.setDbCredentials(serverId, name, user, password)),
    listDockerVolumes: (serverId) => delay(latency * 3, () => mockDockerVolumes(serverId)),

    // Terminal (SDD §14.11).
    listTerminalTargets: () => delay(latency, () => terminal.targets()),
    openTerminal: (req, streams) => delay(latency * 3, () => terminal.open(req, streams, Date.now())),
    writeTerminal: (terminalId, data) => delay(0, () => terminal.write(terminalId, data)),
    resizeTerminal: (terminalId, cols, rows) => delay(0, () => terminal.resize(terminalId, cols, rows)),
    closeTerminal: (terminalId) => delay(latency / 2, () => terminal.close(terminalId)),
    closeAllTerminals: () => delay(0, () => terminal.closeAll()),
    openTerminalLink: (url) => delay(0, () => void window.open(url, '_blank', 'noopener,noreferrer')),

    setWebhook: (url) => delay(latency, () => ops.setWebhook(url, Date.now())),
    testWebhook: (url) => delay(latency * 8, () => ops.testWebhook(url)),
    verifyVersion: (versionId) => delay(latency * 10, () => ops.verifyVersion(versionId, Date.now())),
    startVerification: () => delay(latency, () => ops.startVerification(Date.now())),
    previewRebuildCatalog: () => delay(latency * 6, () => ops.previewRebuild()),
    rebuildCatalog: () =>
      delay(latency * 6, () => {
        // After "Recuperar desde mis copias": the versions its catalog describes come back.
        if (destinations.recoveryPending) {
          destinations.recoveryPending = false;
          // As many as the snapshot said (its preview), spread over the recovered tasks.
          const empty = world.plans.filter((p) => p.versions.length === 0);
          if (empty.length > 0) ops.addOrphans(empty, Math.max(1, Math.round(destinations.snapshotVersions / empty.length)), Date.now());
        }
        return ops.rebuild(Date.now());
      }),
    exportConfig: (req) => delay(latency * 3, () => ops.exportConfig(req, Date.now())),
    previewImport: (xml, password) => delay(latency * 3, () => ops.previewImport(xml, password)),
    importConfig: (req) => delay(latency * 4, () => ops.importConfig(req, Date.now())),
    // Space watch and notification centre (SDD §10.9, §10.10).
    getSpaceOverview: (subject) => delay(latency, () => alerts.overview(subject, Date.now())),
    setSpaceWatch: (subject, enabled, policy) => delay(latency, () => alerts.setWatch(subject, enabled, policy)),
    checkSpaceNow: (subject) => delay(latency * 6, () => alerts.check(subject, Date.now())),
    listAlerts: (filter, page) => delay(latency, () => alerts.list(filter, page)),
    getAlertSummary: () => delay(latency / 2, () => alerts.summary()),
    markAlertsRead: (alertIds) => delay(latency / 2, () => alerts.markRead(alertIds)),
    resolveAlert: (alertId) => delay(latency, () => alerts.resolve(alertId, Date.now())),
    clearResolvedAlerts: () => delay(latency, () => alerts.clearResolved()),
    // Arka in the background (SDD §14.15): in the browser the "windows" are the same page.
    // Interface preferences (SDD §14.3 "Disposición personal").
    ...uiPrefs,
    // Bandwidth limits (SDD §10.17).
    ...bandwidth,
    ...createMockUpdates(updates, (value, factor = 1) => delay(latency * factor, value)),
    ...createMockStats((value) => delay(latency, value), world, destinations, () => engine.schematic(Date.now()).localNode, () => engine.listPlans(Date.now())),
    getTrayStatus: () => delay(latency / 2, () => tray.status(Date.now())),
    pauseSchedule: (until) => delay(latency, () => engine.pauseSchedule(until, Date.now())),
    resumeSchedule: () => delay(latency, () => engine.resumeSchedule(Date.now())),
    runAllPlansNow: () =>
      delay(latency, () => {
        const now = Date.now();
        let queued = 0;
        for (const p of engine.listPlans(now)) {
          if (!p.enabled || p.activeRunId) continue;
          try {
            engine.startRun(p.id, 'manual', now);
            queued += 1;
          } catch {
            // Offline server or no room: skipped, as the backend does.
          }
        }
        return queued;
      }),
    openMainWindow: (target) =>
      delay(0, () => {
        tray.opened.push(target ?? null);
        // In the browser the panel is a page (`?view=tray`): "the main window" is the app.
        if (typeof window !== 'undefined' && new URLSearchParams(window.location.search).get('view') === 'tray') {
          window.location.assign(`/#/${mainRoute(target)}`);
          return;
        }
        if (target) engine.appNavigate.emit({ target });
      }),
    resizeTrayPanel: () => Promise.resolve(),
    hideTrayPanel: () => Promise.resolve(),
    // Destinations (SDD §6.11).
    listDestinations: () => delay(latency, () => destinations.list(allVersions(), engine.listPlans(Date.now()), engine.schematic(Date.now()).localNode)),
    getDestinationDetail: (id) => delay(latency, () => destinations.detail(id, allVersions(), engine.listPlans(Date.now()))),
    detectVolumes: () => delay(latency, () => destinations.detect()),
    browseDestination: (target, path) =>
      delay(latency, () => {
        // A remote draft is browsed with the credentials typed in the wizard (in memory).
        if ('draft' in target && target.draft.location.type === 'remote' && !target.draft.location.host) {
          throw new BackendError('invalid_input');
        }
        return destinations.browse(path);
      }),
    locateVolume: (path) => delay(latency, () => destinations.locate(path)),
    addDestination: (name, draft) => delay(latency * 2, () => destinations.add(name, draft, Date.now())),
    updateDestination: (id, name, kind) => delay(latency, () => destinations.update(id, name, kind)),
    removeDestination: (id) => delay(latency, () => destinations.remove(id)),
    testDestination: (target, measure) => delay(latency * 6, () => destinations.test(target, measure)),
    trustDestinationHostKey: (id, fingerprint) => delay(latency, () => destinations.trust(id, fingerprint)),
    moveDestinationRoot: (id, root) => delay(latency * 4, () => destinations.move(id, root)),
    ejectDestination: (id) => delay(latency * 3, () => destinations.eject(id)),
    ejectVolume: (target) => delay(latency * 3, () => destinations.ejectVolume(target)),
    deliverPendingCopies: (id) => delay(latency, () => destinations.deliver(id, allVersions(), engine.listPlans(Date.now()))),
    getDedupRepository: (id) => delay(latency, () => destinations.dedupRepository(id, allVersions(), engine.listPlans(Date.now()))),
    compactRepository: (id) => delay(latency, () => destinations.compact(id)),
    repairRepository: () =>
      delay(latency * 2, () => ({
        lostChunks: 0,
        repairedChunks: 0,
        stillLost: 0,
        bytesWritten: 0,
        sources: [],
        lockedSources: [],
        restoredCopies: 0,
      })),
    repairVersion: (versionId) =>
      delay(latency * 4, () => {
        const outcome = { versionId, recovered: [], queued: [], waiting: [], unreachable: [], notTargets: [], lockedSources: [], awaySources: [] };
        if (destinations.repairFromCopy(versionId)) return { ...outcome, status: 'available', queued: [platformWording('Este Mac')], unrecoverable: false };
        const { status } = ops.verifyVersion(versionId, Date.now());
        return status === 'available'
          ? { ...outcome, status, recovered: [platformWording('Este Mac')], unrecoverable: false }
          : { ...outcome, status, unrecoverable: true };
      }),
    exportVersionAsZip: (versionId, folder) =>
      delay(latency * 3, () => ({
        path: `${folder}/${versionId}.zip`,
        sizeBytes: 1_048_576,
        sha256: '0'.repeat(64),
        files: 3,
      })),
    onDestinationProgress: (listener) => destinations.progress.on(listener),
    previewDestinationTransfer: (r) => delay(latency * 2, () => destinations.previewTransfer(r, allVersions(), engine.listPlans(Date.now()))),
    transferDestination: (r) => delay(latency * 2, () => destinations.transfer(r, allVersions(), engine.listPlans(Date.now()))),
    resumeDestinationTransfer: (id) => delay(latency, () => destinations.resumeTransfer(id, allVersions())),
    cancelDestinationTransfer: (id) => delay(latency, () => destinations.cancelTransfer(id)),
    getDestinationTransfer: (id) => delay(latency, () => destinations.getTransfer(id)),
    listDestinationTransfers: (openOnly) => delay(latency, () => destinations.listTransfers(openOnly)),
    setDestinationQuota: (id, quota) => delay(latency, () => destinations.setQuota(id, quota)),
    previewDestinationQuota: (id, quota) => delay(latency, () => destinations.previewQuota(id, quota, allVersions(), engine.listPlans(Date.now()))),
    onTransferProgress: (listener) => destinations.transferProgress.on(listener),
    // Encryption, speed and recovery (SDD §6.11.1, §16.1, §16.2).
    prepareDestinationEncryption: () => delay(latency, () => destinations.prepareEncryption()),
    enableDestinationEncryption: (id, password, recoveryKey, remember, previousPassword) =>
      delay(latency * 4, () => destinations.enableEncryption(id, password, recoveryKey, remember, previousPassword)),
    changeDestinationPassword: (id, current, newPassword, remember) => delay(latency * 4, () => destinations.changePassword(id, current, newPassword, remember)),
    rotateDestinationKey: (id, password, recoveryKey) => delay(latency * 4, () => destinations.rotateKey(id, password, recoveryKey)),
    disableDestinationEncryption: (id) => delay(latency, () => destinations.disableEncryption(id)),
    unlockDestination: (id, credential, remember) => delay(latency * 4, () => destinations.unlock(id, credential, remember)),
    lockDestination: (id) => delay(latency, () => destinations.lock(id)),
    getDestinationAdvice: (planId, sizeBytes) => delay(latency, () => destinations.advice(planId, sizeBytes, allVersions(), engine.listPlans(Date.now()))),
    detectRecoverySources: () => delay(latency * 2, () => destinations.recoverySources()),
    openRecoverySource: (source, credential, remember) => delay(latency * 4, () => destinations.openRecovery(source, credential, remember)),
    getRecoverySnapshot: (id) => delay(latency * 2, () => destinations.recoverySnapshot(id)),
    // Daily operations (SDD §10.12–§10.14): scripts, conditions, report, e-mail, calendar, SSH import.
    getDailySettings: () => delay(latency, () => daily.getSettings(Date.now())),
    updateDailySettings: (input) => delay(latency, () => daily.update(input)),
    setEmailPassword: (password) => delay(latency, () => daily.setPassword(password)),
    testEmail: () => delay(latency * 4, () => daily.testEmail()),
    testHook: (req) => delay(latency * 3, () => daily.testHook(req)),
    checkRunConditions: (planId) => delay(latency / 2, () => daily.check(planId)),
    listDeferredRuns: () => delay(latency / 2, () => daily.deferred(Date.now())),
    getWeeklyReport: (period) =>
      delay(latency * 2, () => {
        const report = daily.report(period, Date.now());
        const drills = drill.report(Date.parse(report.from), Date.parse(report.to));
        return { ...report, drills, allGood: report.allGood && drills.failed === 0 };
      }),
    sendReportNow: () => delay(latency * 3, () => daily.sendReport(Date.now())),
    exportReportHtml: () => delay(latency, () => '~/Downloads/arka-informe.html'),
    getCalendar: (from, to) => delay(latency, () => daily.calendar(from, to, Date.now())),
    previewRetime: (req) => delay(latency / 2, () => daily.retime(req, Date.now())),
    previewSshImport: () => delay(latency * 2, () => daily.sshPreview()),
    importSshHosts: (hosts) => delay(latency * 3, () => daily.sshImport(hosts)),
    // Restore drills (SDD §10.11).
    startDrill: (versionId) => delay(latency, () => drill.start(versionId, Date.now())),
    cancelDrill: (drillId) => delay(latency, () => drill.cancel(drillId)),
    getDrillStatus: () => delay(latency / 2, () => drill.status()),
    listDrills: (query) => delay(latency, () => drill.list(query)),
    getDrillSettings: () => delay(latency, () => drill.settings(Date.now())),
    updateDrillSettings: (input) => delay(latency, () => drill.updateSettings(input)),
    setPlanDrill: (input) => delay(latency, () => drill.setPlan(input)),
    onAppNotification: (listener) => engine.appNotification.on(listener),
    onAppNavigate: (listener) => engine.appNavigate.on(listener),
  };
}
