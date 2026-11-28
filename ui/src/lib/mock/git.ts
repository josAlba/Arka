/**
 * Git on the servers in the browser (SDD §6.14, §14.10): a few repositories with a real
 * history (branches, merges, tags, a remote one fetch ahead), the capability of each access,
 * the impact preview and the operations with their confirmation, safety copy and audit.
 *
 * - web-01 (SFTP with exec, git 2.43): `/var/www/shop` (known) and `/var/www/blog` (found by
 *   the first detection). Commands mode.
 * - legacy (SFTP without exec): `/srv/legacy-app`, read-only (`.git` read from the files).
 */
import type { AccessKind, ActivityDto } from '../contracts';
import type {
  ExecCapabilityDto,
  GitChangedFileDto,
  GitCommitDetailDto,
  GitCommitDto,
  GitDetectionDto,
  GitFileChangeDto,
  GitGraphDto,
  GitImpactDto,
  GitMode,
  GitOperationDto,
  GitOperationResultDto,
  GitPreviewDto,
  GitRefDto,
  GitRefKind,
  GitRepositoriesDto,
  GitRepositoryDto,
  GitStatusDto,
  SafetyOptionDto,
} from '../contracts-git';
import { shortId } from '../contracts-git';
import { BackendError } from '../errors';
import type { MockWorld } from './world';

const HOUR = 3_600_000;

interface MockCommit {
  id: string;
  parents: string[];
  authorName: string;
  authorEmail: string;
  authoredAt: number;
  summary: string;
  body?: string;
  files: GitChangedFileDto[];
}

interface MockRef {
  kind: GitRefKind;
  target: string;
  upstream?: string;
}

interface MockRepo {
  dto: GitRepositoryDto;
  commits: Map<string, MockCommit>;
  refs: Map<string, MockRef>;
  /** The branch of `HEAD`, or a detached commit. */
  head: { branch: string } | { commit: string };
  changes: GitFileChangeDto[];
  /** Commits the remote has and a fetch brings (onto `origin/<branch>`). */
  pending: { branch: string; commits: MockCommit[] } | null;
  busy: boolean;
}

/** A known working tree of a server (detected or not yet). */
interface Seed {
  serverId: string;
  path: string;
  access: AccessKind;
  build: (now: number) => Omit<MockRepo, 'dto' | 'busy'>;
  known: boolean;
}

const PEOPLE: readonly [string, string][] = [
  ['Ana García', 'ana@acme.es'],
  ['Luis Romero', 'luis@acme.es'],
  ['Marta Gil', 'marta@acme.es'],
  ['Deploy bot', 'deploy@acme.es'],
];

function hex40(seed: string): string {
  let out = '';
  let h = 0x811c9dc5;
  for (let round = 0; out.length < 40; round++) {
    for (let i = 0; i < seed.length; i++) {
      h ^= seed.charCodeAt(i) + round;
      h = Math.imul(h, 0x01000193) >>> 0;
    }
    out += h.toString(16).padStart(8, '0');
  }
  return out.slice(0, 40);
}

/** Builds a history oldest first; every commit is one step later than the last. */
class History {
  readonly commits = new Map<string, MockCommit>();
  private t: number;
  private n = 0;

  constructor(
    private readonly name: string,
    start: number,
    private readonly step: number,
  ) {
    this.t = start;
  }

  add(summary: string, parents: string[], who = 0, files: GitChangedFileDto[] = [], body?: string): string {
    this.n++;
    this.t += this.step;
    const [authorName, authorEmail] = PEOPLE[who % PEOPLE.length] ?? PEOPLE[0] ?? ['Ana', 'ana@acme.es'];
    const id = hex40(`${this.name}:${this.n}:${summary}`);
    this.commits.set(id, { id, parents, authorName, authorEmail, authoredAt: this.t, summary, files, ...(body ? { body } : {}) });
    return id;
  }

  /** A commit that is not part of the history yet (the remote one fetch ahead). */
  later(summary: string, parent: string, who: number, files: GitChangedFileDto[]): MockCommit {
    this.n++;
    this.t += this.step;
    const [authorName, authorEmail] = PEOPLE[who % PEOPLE.length] ?? ['Ana', 'ana@acme.es'];
    return { id: hex40(`${this.name}:${this.n}:${summary}`), parents: [parent], authorName, authorEmail, authoredAt: this.t, summary, files };
  }
}

const mod = (path: string, additions: number, deletions: number): GitChangedFileDto => ({ path, kind: 'modified', additions, deletions });
const add = (path: string, additions: number): GitChangedFileDto => ({ path, kind: 'added', additions, deletions: 0 });

/** The shop: `main`, `develop`, features merged, releases tagged, a hotfix and work in flight. */
function shop(now: number): Omit<MockRepo, 'dto' | 'busy'> {
  const h = new History('shop', now - 70 * 24 * HOUR, 22 * HOUR);
  let main = h.add('Primera versión de la tienda', [], 0, [add('index.php', 42), add('composer.json', 18), add('src/Cart.php', 120)], 'Estructura inicial con el carrito y el catálogo.');
  let develop = h.add('Configura el entorno de desarrollo', [main], 1, [add('.env.example', 12)]);
  const features: [string, string[]][] = [
    ['feature/checkout', ['Pasarela de pago en el checkout', 'Valida la dirección de envío', 'Tests del checkout']],
    ['feature/search', ['Búsqueda por texto del catálogo', 'Índice de productos']],
    ['feature/coupons', ['Cupones de descuento', 'Caducidad de los cupones', 'Límite por cliente']],
    ['feature/invoices', ['Facturas en PDF', 'Numeración de facturas']],
    ['feature/stock', ['Avisos de stock bajo', 'Reserva de stock en el carrito']],
    ['feature/i18n', ['Traducción al inglés', 'Selector de idioma']],
  ];
  const tags: [string, string][] = [];
  let f = 0;
  for (let release = 1; release <= 3; release++) {
    for (let k = 0; k < 2; k++, f++) {
      const [branch, steps] = features[f] ?? ['feature/x', ['Cambio']];
      let tip = develop;
      steps.forEach((s, i) => {
        tip = h.add(s, [tip], f + i, [mod(`src/${branch.split('/')[1] ?? 'x'}.php`, 30 + i * 7, 4 + i)]);
      });
      develop = h.add(`Merge branch '${branch}' into develop`, [develop, tip], 0);
      if (k === 0) develop = h.add('Actualiza dependencias', [develop], 3, [mod('composer.lock', 210, 188)]);
    }
    if (release === 2) {
      const hotfix = h.add('Corrige el redondeo del IVA', [main], 1, [mod('src/Cart.php', 3, 2)]);
      main = h.add("Merge branch 'hotfix/iva'", [main, hotfix], 1);
      develop = h.add("Merge branch 'hotfix/iva' into develop", [develop, hotfix], 1);
    }
    main = h.add(`Merge branch 'develop' (versión 1.${release})`, [main, develop], 0);
    tags.push([`v1.${release}.0`, main]);
  }
  // In flight: develop moves on and a feature that is not merged yet.
  develop = h.add('Rediseño de la ficha de producto', [develop], 2, [mod('templates/product.twig', 64, 31)]);
  let wip = h.add('Checkout en una sola página', [develop], 2, [add('src/Checkout/OnePage.php', 140)]);
  wip = h.add('Guarda el carrito entre sesiones', [wip], 2, [mod('src/Cart.php', 25, 6)]);
  develop = h.add('Mejora el SEO de las categorías', [develop], 1, [mod('templates/category.twig', 12, 3)]);
  const pending = [
    h.later('Corrige los gastos de envío a Canarias', main, 1, [mod('src/Shipping.php', 9, 4)]),
  ];
  const second = pending[0];
  if (second) pending.push(h.later('Sube el límite de subida de imágenes', second.id, 3, [mod('config/app.php', 1, 1)]));
  const refs = new Map<string, MockRef>([
    ['main', { kind: 'local', target: main, upstream: 'origin/main' }],
    ['develop', { kind: 'local', target: develop, upstream: 'origin/develop' }],
    ['feature/checkout-v2', { kind: 'local', target: wip }],
    ['origin/main', { kind: 'remote', target: main }],
    ['origin/develop', { kind: 'remote', target: develop }],
    ['origin/release/2.0', { kind: 'remote', target: develop }],
    ...tags.map(([name, target]): [string, MockRef] => [name, { kind: 'tag', target }]),
  ]);
  return {
    commits: h.commits,
    refs,
    head: { branch: 'main' },
    changes: [
      { path: 'config/app.php', kind: 'modified', staged: false },
      { path: 'public/robots.txt', kind: 'modified', staged: true },
      { path: 'storage/debug.log', kind: 'untracked', staged: false },
    ],
    pending: { branch: 'main', commits: pending },
  };
}

function blog(now: number): Omit<MockRepo, 'dto' | 'busy'> {
  const h = new History('blog', now - 9 * 24 * HOUR, 30 * HOUR);
  let tip = h.add('Instala WordPress', [], 3, [add('wp-config.php', 90)]);
  for (const s of ['Tema propio', 'Plugin de caché', 'Formulario de contacto', 'Política de privacidad']) {
    tip = h.add(s, [tip], 2, [mod('wp-content/themes/acme/style.css', 20, 5)]);
  }
  return {
    commits: h.commits,
    refs: new Map([
      ['main', { kind: 'local', target: tip, upstream: 'origin/main' }],
      ['origin/main', { kind: 'remote', target: tip }],
    ]),
    head: { branch: 'main' },
    changes: [],
    pending: null,
  };
}

function legacy(now: number): Omit<MockRepo, 'dto' | 'busy'> {
  const h = new History('legacy', now - 400 * 24 * HOUR, 90 * HOUR);
  let master = h.add('Import inicial', [], 1, [add('index.php', 300)]);
  for (const s of ['Login de clientes', 'Exportación a CSV', 'Parche de seguridad']) master = h.add(s, [master], 1);
  let fix = h.add('Arregla las fechas', [master], 2);
  fix = h.add('Zona horaria del servidor', [fix], 2);
  master = h.add('Informe mensual', [master], 1);
  master = h.add("Merge branch 'fechas'", [master, fix], 1);
  master = h.add('Última versión en producción', [master], 1);
  return {
    commits: h.commits,
    refs: new Map([
      ['master', { kind: 'local', target: master }],
      ['v3.2', { kind: 'tag', target: master }],
    ]),
    head: { branch: 'master' },
    changes: [{ path: 'index.php', kind: 'modified', staged: false }],
    pending: null,
  };
}

const SEEDS: Seed[] = [
  { serverId: 'srv-web-01', path: '/var/www/shop', access: 'sftp', build: shop, known: true },
  { serverId: 'srv-web-01', path: '/var/www/blog', access: 'sftp', build: blog, known: false },
  { serverId: 'srv-legacy', path: '/srv/legacy-app', access: 'sftp', build: legacy, known: true },
];

/** `git --version` through exec, per server (`null`: the login cannot run commands). */
const GIT_VERSION: Record<string, string | null> = { 'srv-web-01': '2.43.0', 'srv-legacy': null, 'srv-nas-media': '2.39.2' };

const SAFE_REF = /^(?!-)(?!.*\.\.)(?!.*\/\/)[A-Za-z0-9._/-]+(?<![./])$/;

export class MockGit {
  private repos = new Map<string, MockRepo>();
  private capabilities = new Map<string, ExecCapabilityDto>();
  private seq = 0;

  constructor(
    private readonly world: MockWorld,
    private readonly invalidate: (keys: string[][]) => void,
    private readonly now: () => number = Date.now,
  ) {
    const at = this.now();
    for (const seed of SEEDS.filter((s) => s.known)) this.create(seed, at, false);
    for (const [serverId, version] of Object.entries(GIT_VERSION)) {
      if (serverId === 'srv-nas-media') continue;
      this.capabilities.set(`${serverId}|sftp`, { serverId, access: 'sftp', canExec: version !== null, ...(version ? { gitVersion: version } : {}), checkedAt: new Date(at - 2 * HOUR).toISOString() });
    }
  }

  private create(seed: Seed, at: number, pinned: boolean): MockRepo {
    const mode: GitMode = GIT_VERSION[seed.serverId] ? 'commands' : 'readOnly';
    const id = `repo-${seed.serverId.replace('srv-', '')}-${seed.path.split('/').at(-1) ?? 'x'}`;
    const repo: MockRepo = {
      dto: { id, serverId: seed.serverId, access: seed.access, path: seed.path, name: seed.path.split('/').at(-1) ?? '/', mode, detectedAt: new Date(at - 3 * 24 * HOUR).toISOString(), pinned },
      ...seed.build(at),
      busy: false,
    };
    this.repos.set(id, repo);
    return repo;
  }

  private server(serverId: string) {
    const s = this.world.servers.find((x) => x.id === serverId);
    if (!s) throw new BackendError('server_not_found');
    return s;
  }

  private repo(repoId: string): MockRepo {
    const r = this.repos.get(repoId);
    if (!r) throw new BackendError('not_found');
    return r;
  }

  private audit(repo: MockRepo, level: ActivityDto['level'], message: string): void {
    const entry: ActivityDto = { id: (this.world.activity.at(-1)?.id ?? 0) + 1, ts: new Date(this.now()).toISOString(), category: 'git', level, serverId: repo.dto.serverId, message };
    this.world.activity.push(entry);
  }

  private changed(): void {
    this.invalidate([['git'], ['activity']]);
  }

  // --- Queries ---------------------------------------------------------------------------

  list(serverId?: string): GitRepositoriesDto {
    return {
      repositories: [...this.repos.values()].filter((r) => !serverId || r.dto.serverId === serverId).map((r) => ({ ...r.dto })).sort((a, b) => a.path.localeCompare(b.path)),
      capabilities: [...this.capabilities.values()].filter((c) => !serverId || c.serverId === serverId),
    };
  }

  private commitDto(c: MockCommit): GitCommitDto {
    return { id: c.id, parents: [...c.parents], authorName: c.authorName, authorEmail: c.authorEmail, authoredAt: new Date(c.authoredAt).toISOString(), summary: c.summary };
  }

  private headId(repo: MockRepo): string | undefined {
    return 'branch' in repo.head ? repo.refs.get(repo.head.branch)?.target : repo.head.commit;
  }

  private ancestors(repo: MockRepo, tip: string | undefined): Set<string> {
    const seen = new Set<string>();
    const stack = tip ? [tip] : [];
    while (stack.length) {
      const id = stack.pop() ?? '';
      if (seen.has(id)) continue;
      seen.add(id);
      stack.push(...(repo.commits.get(id)?.parents ?? []));
    }
    return seen;
  }

  /** `from..to`: commits of `to` that `from` lacks. */
  private range(repo: MockRepo, from: string | undefined, to: string | undefined): MockCommit[] {
    const base = this.ancestors(repo, from);
    return [...this.ancestors(repo, to)].filter((id) => !base.has(id)).map((id) => repo.commits.get(id)).filter((c): c is MockCommit => !!c).sort((a, b) => b.authoredAt - a.authoredAt);
  }

  status(repoId: string): GitStatusDto {
    const repo = this.repo(repoId);
    const branch = 'branch' in repo.head ? repo.head.branch : undefined;
    const head = this.headId(repo);
    const upstream = branch ? repo.refs.get(branch)?.upstream : undefined;
    const up = upstream ? repo.refs.get(upstream)?.target : undefined;
    const commit = head ? repo.commits.get(head) : undefined;
    return {
      repoId,
      mode: repo.dto.mode,
      ...(branch ? { branch } : {}),
      ...(commit ? { head: this.commitDto(commit) } : {}),
      ...(upstream ? { upstream } : {}),
      ahead: up ? this.range(repo, up, head).length : 0,
      behind: up ? this.range(repo, head, up).length : 0,
      changes: repo.dto.mode === 'readOnly' ? repo.changes.filter((c) => c.kind !== 'untracked') : repo.changes.map((c) => ({ ...c })),
      changesTruncated: false,
      probable: repo.dto.mode === 'readOnly',
    };
  }

  graph(repoId: string, skip = 0, limit = 200): GitGraphDto {
    const repo = this.repo(repoId);
    const tips = [...repo.refs.values()].map((r) => r.target);
    const head = this.headId(repo);
    const all = new Set<string>();
    for (const tip of [...tips, ...(head ? [head] : [])]) for (const id of this.ancestors(repo, tip)) all.add(id);
    const ordered = [...all].map((id) => repo.commits.get(id)).filter((c): c is MockCommit => !!c).sort((a, b) => b.authoredAt - a.authoredAt);
    const page = ordered.slice(skip, skip + limit);
    const refs: GitRefDto[] = [...repo.refs.entries()].map(([name, r]) => ({ name, kind: r.kind, target: r.target, ...(r.upstream ? { upstream: r.upstream } : {}) })).sort((a, b) => a.name.localeCompare(b.name));
    return {
      commits: page.map((c) => this.commitDto(c)),
      refs,
      ...(head ? { head } : {}),
      ...('branch' in repo.head ? { headBranch: repo.head.branch } : {}),
      hasMore: skip + limit < ordered.length,
      skip,
    };
  }

  commit(repoId: string, sha: string): GitCommitDetailDto {
    const repo = this.repo(repoId);
    const c = repo.commits.get(sha) ?? [...repo.commits.values()].find((x) => x.id.startsWith(sha));
    if (!c) throw new BackendError('not_found');
    const readOnly = repo.dto.mode === 'readOnly';
    return {
      commit: this.commitDto(c),
      message: c.body ? `${c.summary}\n\n${c.body}` : c.summary,
      committerName: c.authorName,
      committerEmail: c.authorEmail,
      committedAt: new Date(c.authoredAt).toISOString(),
      files: readOnly ? [] : c.files.map((f) => ({ ...f })),
      filesAvailable: !readOnly,
    };
  }

  // --- Operations ------------------------------------------------------------------------

  private resolve(repo: MockRepo, name: string): string | undefined {
    if (/^[0-9a-f]{7,40}$/.test(name)) return [...repo.commits.keys()].find((id) => id.startsWith(name));
    return repo.refs.get(name)?.target ?? repo.refs.get(`origin/${name}`)?.target;
  }

  private check(op: GitOperationDto): void {
    const name = op.kind === 'checkout' || op.kind === 'forceCheckout' ? op.branch : op.kind === 'resetHard' ? op.to : null;
    if (name !== null && !SAFE_REF.test(name.trim())) throw new BackendError('invalid_input');
  }

  private safetyOption(repo: MockRepo): SafetyOptionDto {
    const plan = this.world.plans.find((p) => p.resource.serverId === repo.dto.serverId && p.source.kind === 'files' && (repo.dto.path === p.source.root || repo.dto.path.startsWith(`${p.source.root}/`)));
    return plan ? { kind: 'backup', planId: plan.resource.id, planName: plan.name } : { kind: 'stash' };
  }

  private impact(repo: MockRepo, op: GitOperationDto): GitImpactDto {
    const modified = repo.changes.filter((c) => c.kind !== 'untracked').map((c) => c.path);
    const untracked = repo.changes.filter((c) => c.kind === 'untracked').map((c) => c.path);
    const head = this.headId(repo);
    const base: GitImpactDto = { modified, untracked, lostCommits: [], lostCommitsTotal: 0, incoming: 0 };
    if (op.kind === 'pull') return { ...base, incoming: this.status(repo.dto.id).behind };
    if (op.kind === 'checkout' || op.kind === 'forceCheckout') {
      const target = this.resolve(repo, op.branch);
      if (!target) throw new BackendError('not_found');
      return { ...base, target };
    }
    if (op.kind === 'resetHard') {
      const target = this.resolve(repo, op.to);
      if (!target) throw new BackendError('not_found');
      const lost = this.range(repo, target, head);
      return { ...base, target, lostCommits: lost.slice(0, 50).map((c) => ({ id: c.id, summary: c.summary })), lostCommitsTotal: lost.length };
    }
    return base;
  }

  private destructive(op: GitOperationDto, impact: GitImpactDto): boolean {
    return op.kind === 'forceCheckout' || op.kind === 'resetHard' || (op.kind === 'checkout' && impact.modified.length + impact.untracked.length > 0);
  }

  private word(repo: MockRepo, op: GitOperationDto): string {
    if (op.kind === 'checkout' || op.kind === 'forceCheckout') return op.branch.trim();
    return 'branch' in repo.head ? repo.head.branch : 'HEAD';
  }

  preview(repoId: string, op: GitOperationDto): GitPreviewDto {
    const repo = this.repo(repoId);
    if (repo.dto.mode === 'readOnly') throw new BackendError('git_read_only');
    this.check(op);
    const impact = this.impact(repo, op);
    const destructive = this.destructive(op, impact);
    return {
      operation: op,
      impact,
      destructive,
      ...(destructive ? { confirmationWord: this.word(repo, op) } : {}),
      safety: destructive ? this.safetyOption(repo) : { kind: 'none' },
      ...('branch' in repo.head ? { currentBranch: repo.head.branch } : {}),
    };
  }

  /** Validates and takes the repository; `settle` runs the operation after the delay. */
  begin(repoId: string, op: GitOperationDto, confirmation: string | undefined, safetyBackup: boolean): () => GitOperationResultDto {
    const repo = this.repo(repoId);
    if (repo.dto.mode === 'readOnly') throw new BackendError('git_read_only');
    if (repo.busy) throw new BackendError('git_busy');
    const preview = this.preview(repoId, op);
    if (preview.destructive && confirmation?.trim() !== preview.confirmationWord) throw new BackendError('git_not_confirmed');
    repo.busy = true;
    return () => {
      try {
        return this.apply(repo, op, preview, safetyBackup);
      } finally {
        repo.busy = false;
        this.changed();
      }
    };
  }

  private apply(repo: MockRepo, op: GitOperationDto, preview: GitPreviewDto, safetyBackup: boolean): GitOperationResultDto {
    const from = this.headId(repo);
    let safety: GitOperationResultDto['safety'] = { kind: 'none', stashed: false };
    let safetyText = '';
    if (preview.destructive && safetyBackup) {
      if (preview.safety.kind === 'backup') {
        safety = { kind: 'backup', runId: `run-git-safety-${++this.seq}`, stashed: false };
        safetyText = ` · con copia previa (${preview.safety.planName ?? ''})`;
      } else {
        const stashed = repo.changes.length > 0;
        repo.changes = [];
        safety = { kind: 'stash', stashed };
        safetyText = stashed ? ' · cambios guardados con git stash' : ' · sin cambios que guardar';
      }
    }
    const branch = 'branch' in repo.head ? repo.head.branch : undefined;
    const where = `Git en ${this.server(repo.dto.serverId).name} (${repo.dto.path})`;
    let output = '';
    let label = op.kind as string;
    const fail = (message: string): never => {
      this.audit(repo, 'error', `${where}: ${label} falló: ${message}`);
      throw new BackendError('connector', undefined, message);
    };
    switch (op.kind) {
      case 'fetch': {
        if (repo.pending) {
          const { branch: b, commits } = repo.pending;
          for (const c of commits) repo.commits.set(c.id, c);
          const ref = repo.refs.get(`origin/${b}`);
          const last = commits.at(-1);
          if (ref && last) {
            output = `From github.com:acme/${repo.dto.name}\n   ${shortId(ref.target)}..${shortId(last.id)}  ${b}       -> origin/${b}`;
            ref.target = last.id;
          }
          repo.pending = null;
        }
        break;
      }
      case 'pull': {
        label = `pull (${op.strategy === 'ffOnly' ? 'solo avance rápido' : op.strategy})`;
        const upstream = branch ? repo.refs.get(branch)?.upstream : undefined;
        const up = upstream ? repo.refs.get(upstream)?.target : undefined;
        if (!branch || !up) return fail('There is no tracking information for the current branch.');
        if (preview.impact.incoming === 0) {
          output = 'Already up to date.';
          break;
        }
        const ahead = this.status(repo.dto.id).ahead;
        const local = repo.refs.get(branch);
        if (!local) return fail('unknown branch');
        if (ahead > 0 && op.strategy === 'ffOnly') return fail('Not possible to fast-forward, aborting.');
        if (ahead > 0 && op.strategy === 'merge') {
          const h = new History(`${repo.dto.id}-merge-${++this.seq}`, this.now() - 1000, 1);
          const id = h.add(`Merge branch '${branch}' of github.com:acme/${repo.dto.name}`, [local.target, up], 0);
          const merge = h.commits.get(id);
          if (merge) repo.commits.set(id, merge);
          local.target = id;
        } else {
          local.target = up;
        }
        output = `Updating ${shortId(from ?? '')}..${shortId(local.target)}\nFast-forward`;
        break;
      }
      case 'checkout':
      case 'forceCheckout': {
        const name = op.branch.trim();
        label = op.kind === 'checkout' ? `checkout de ${name}` : `checkout forzado de ${name}`;
        if (!repo.refs.has(name) || repo.refs.get(name)?.kind !== 'local') {
          const remote = repo.refs.get(`origin/${name}`);
          if (!remote) return fail(`pathspec '${name}' did not match any file(s) known to git`);
          repo.refs.set(name, { kind: 'local', target: remote.target, upstream: `origin/${name}` });
        }
        repo.head = { branch: name };
        if (op.kind === 'forceCheckout') repo.changes = repo.changes.filter((c) => c.kind === 'untracked');
        output = `Switched to branch '${name}'`;
        break;
      }
      case 'resetHard': {
        label = `reset --hard a ${op.to.trim()}`;
        const target = preview.impact.target;
        if (!target) return fail('unknown revision');
        if (branch) {
          const ref = repo.refs.get(branch);
          if (ref) ref.target = target;
        } else {
          repo.head = { commit: target };
        }
        repo.changes = repo.changes.filter((c) => c.kind === 'untracked');
        output = `HEAD is now at ${shortId(target)} ${repo.commits.get(target)?.summary ?? ''}`;
        break;
      }
    }
    const to = this.headId(repo);
    const moved = from && to && from !== to ? ` · ${shortId(from)} → ${shortId(to)}` : '';
    this.audit(repo, op.kind === 'forceCheckout' || op.kind === 'resetHard' ? 'warn' : 'info', `${where}: ${label}${moved}${safetyText}`);
    return { ...(from ? { from } : {}), ...(to ? { to } : {}), output, safety };
  }

  // --- Repositories and capabilities ------------------------------------------------------

  detect(serverId: string): GitDetectionDto {
    const server = this.server(serverId);
    const access = (['sftp', 'local', 'ftp'] as const).find((k) => server.accessConfigs.some((a) => a.kind === k));
    if (!access) throw new BackendError('invalid_input');
    const at = this.now();
    let added = 0;
    for (const seed of SEEDS.filter((s) => s.serverId === serverId)) {
      if ([...this.repos.values()].some((r) => r.dto.serverId === serverId && r.dto.path === seed.path)) continue;
      const repo = this.create(seed, at, false);
      repo.dto.detectedAt = new Date(at).toISOString();
      this.audit(repo, 'info', `Repositorio Git detectado en ${server.name}: ${seed.path} (${repo.dto.mode === 'commands' ? 'con comandos' : 'solo lectura'})`);
      added++;
    }
    const roots = [
      ...this.world.plans.filter((p) => p.resource.serverId === serverId && p.source.kind === 'files').map((p) => (p.source.kind === 'files' ? p.source.root : '/')),
      '/var/www',
      '/srv',
      '/home',
    ].filter((r, i, all) => all.indexOf(r) === i && !all.some((o) => o !== r && r.startsWith(`${o}/`)));
    this.changed();
    const version = GIT_VERSION[serverId];
    return {
      repositories: this.list(serverId).repositories,
      added,
      roots,
      mode: access === 'ftp' || !version ? 'readOnly' : 'commands',
      access,
    };
  }

  add(serverId: string, path: string, access?: AccessKind): string {
    const server = this.server(serverId);
    const clean = path.trim().replace(/\/+$/, '') || '/';
    if (!clean.startsWith('/') || clean.split('/').includes('..')) throw new BackendError('invalid_input');
    const known = [...this.repos.values()].find((r) => r.dto.serverId === serverId && (clean === r.dto.path || clean.startsWith(`${r.dto.path}/`)));
    if (known) {
      known.dto.pinned = true;
      this.changed();
      return known.dto.id;
    }
    const seed = SEEDS.find((s) => s.serverId === serverId && (clean === s.path || clean.startsWith(`${s.path}/`)));
    if (!seed) throw new BackendError('not_found');
    const repo = this.create({ ...seed, ...(access ? { access } : {}) }, this.now(), true);
    this.audit(repo, 'info', `Repositorio Git añadido en ${server.name}: ${seed.path} (${repo.dto.mode === 'commands' ? 'con comandos' : 'solo lectura'})`);
    this.changed();
    return repo.dto.id;
  }

  remove(repoId: string): void {
    const repo = this.repo(repoId);
    this.repos.delete(repoId);
    this.audit(repo, 'info', `Repositorio Git olvidado en ${this.server(repo.dto.serverId).name}: ${repo.dto.path} (los ficheros siguen en el servidor)`);
    this.changed();
  }

  probe(serverId: string, access: AccessKind): ExecCapabilityDto {
    this.server(serverId);
    if (access !== 'sftp' && access !== 'local') throw new BackendError('invalid_input');
    const version = GIT_VERSION[serverId] ?? null;
    const dto: ExecCapabilityDto = { serverId, access, canExec: version !== null, ...(version ? { gitVersion: version } : {}), checkedAt: new Date(this.now()).toISOString() };
    this.capabilities.set(`${serverId}|${access}`, dto);
    this.invalidate([['git']]);
    return dto;
  }

  /** e2e: someone pushed again (the remote one fetch ahead). */
  pushFromColleague(repoId: string): void {
    const repo = this.repo(repoId);
    const main = repo.refs.get('origin/main');
    if (!main) return;
    const h = new History(`${repoId}-push-${++this.seq}`, this.now() - 60_000, 1);
    const id = h.add('Actualiza los textos legales', [main.target], 2, [mod('templates/legal.twig', 14, 9)]);
    const c = h.commits.get(id);
    if (c) repo.pending = { branch: 'main', commits: [c] };
  }
}
