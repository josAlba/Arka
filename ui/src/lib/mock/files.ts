/**
 * The server file explorer in the browser (SDD §14.12): an in-memory tree per server (seeded
 * from the roots of its files tasks), atomic saves with conflict detection, the transfer
 * queue (2 jobs at a time per server, progress on the 10 Hz tick) and "Versiones en las
 * copias" from the versions of the covering task.
 */
import type { ActivityDto, TransitDto } from '../contracts';
import type {
  DeletePreviewDto,
  EnqueueDownloadRequestDto,
  EnqueueUploadRequestDto,
  FileAccessKind,
  FileCoverDto,
  FileEntryDto,
  FileExplorerDto,
  FileListingDto,
  FilePlaceDto,
  FileRefDto,
  FileStampDto,
  FileVersionsDto,
  SaveOutcomeDto,
  SaveTextFileRequestDto,
  TextFileDto,
  TransferDto,
  UploadPreviewDto,
  WriteIgnoreFileRequestDto,
} from '../contracts-files';
import { BackendError } from '../errors';
import { ARKAIGNORE, IGNORE_MAX_BYTES, parseIgnore } from '../ignore';
import { setMockIgnoreFile } from './sources';
import { Emitter } from './emitter';
import type { MockServer, MockWorld } from './world';

export const MOCK_TEXT_LIMIT = 5 * 1024 * 1024;

interface Node {
  kind: 'file' | 'directory';
  size: number;
  modifiedAt: number;
  mode: number;
  /** Text files: their content (`\n` endings). Absent: binary or synthetic. */
  content?: string;
  encoding?: 'utf8' | 'latin1';
  lineEnding?: 'lf' | 'crlf';
  binary?: boolean;
}

interface Job {
  dto: TransferDto;
  /** Bytes still to move (synthetic progress). */
  apply: () => void;
}

function hash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, '0').repeat(8);
}

const SECRET = /^(\.env(\..*)?|.*\.env|wp-config\.php|\.htpasswd|.*\.(pem|key|p12|pfx)|id_[a-z0-9]+|.*secret.*)$/i;

export function isSecretLike(name: string): boolean {
  return SECRET.test(name);
}

function parentOf(path: string): string | undefined {
  if (path === '/') return undefined;
  const i = path.lastIndexOf('/');
  return i <= 0 ? '/' : path.slice(0, i);
}

function nameOf(path: string): string {
  return path.slice(path.lastIndexOf('/') + 1);
}

function join(dir: string, name: string): string {
  return dir === '/' ? `/${name}` : `${dir}/${name}`;
}

function checkName(name: string): void {
  if (!name || name === '.' || name === '..' || /[/\\]/.test(name) || [...name].some((c) => c.charCodeAt(0) < 0x20 || c.charCodeAt(0) === 0x7f) || name.trim() !== name) {
    throw invalid('invalid name');
  }
}

function keepBoth(name: string, n: number): string {
  const dot = name.lastIndexOf('.');
  return dot > 0 ? `${name.slice(0, dot)} (${n})${name.slice(dot)}` : `${name} (${n})`;
}

function connectorError(code: string, details: string): Error {
  return new BackendError('connector', 'errors.connector', `connector error ${code}: ${details}`);
}

function invalid(details: string): Error {
  return new BackendError('invalid_input', 'errors.validation.invalidValue', details);
}

const SAMPLE: Record<string, string> = {
  'index.php': "<?php\n// Front controller\nrequire __DIR__ . '/../vendor/autoload.php';\n\n$app = require_once __DIR__ . '/../bootstrap/app.php';\n$app->run();\n",
  '.env': 'APP_NAME=Tienda\nAPP_ENV=production\nAPP_KEY=base64:••••••••\nDB_HOST=127.0.0.1\nDB_DATABASE=shop\nDB_USERNAME=shop\nDB_PASSWORD=••••••••\n',
  'composer.json': '{\n  "name": "tienda/shop",\n  "require": {\n    "php": "^8.3",\n    "laravel/framework": "^11.0"\n  }\n}\n',
  'nginx.conf': 'server {\n    listen 443 ssl;\n    server_name tienda.example.com;\n    root /var/www/shop/public;\n\n    location / {\n        try_files $uri $uri/ /index.php?$query_string;\n    }\n}\n',
  'app.css': ':root {\n  --brand: #0e9f6e;\n}\n\nbody {\n  font-family: Inter, sans-serif;\n  color: #0e1218;\n}\n',
  'README.md': '# Tienda\n\nDespliegue: `git pull && php artisan migrate --force`.\n',
  'wp-config.php': "<?php\ndefine( 'DB_NAME', 'blog' );\ndefine( 'DB_USER', 'blog' );\ndefine( 'DB_PASSWORD', '••••••••' );\n$table_prefix = 'wp_';\n",
  'leeme.txt': 'Fichero en Latin-1: año, niño, café.\n',
};

export class MockFiles {
  readonly transfers = new Emitter<TransferDto[]>();
  private trees = new Map<string, Map<string, Node>>();
  private jobs: Job[] = [];
  private seq = 0;
  private dirty = false;

  constructor(
    private readonly world: MockWorld,
    private readonly invalidate: (keys: string[][]) => void,
    private readonly now: () => number = Date.now,
  ) {
    // e2e: "someone else" changes a file on the server (the save conflict).
    (globalThis as { __arkaFiles?: MockFiles }).__arkaFiles = this;
  }

  private server(serverId: string): MockServer {
    const s = this.world.servers.find((x) => x.id === serverId);
    if (!s) throw new BackendError('server_not_found');
    return s;
  }

  private access(server: MockServer, wanted?: FileAccessKind): FileAccessKind {
    const kinds = server.accessConfigs.map((a) => a.kind);
    if (wanted && kinds.includes(wanted)) return wanted;
    const found = (['sftp', 'ftp', 'local'] as const).find((k) => kinds.includes(k));
    if (!found) throw invalid('no files access');
    return found;
  }

  private tree(serverId: string): Map<string, Node> {
    let tree = this.trees.get(serverId);
    if (tree) return tree;
    tree = new Map();
    this.trees.set(serverId, tree);
    const t0 = this.world.bootedAt;
    const dir = (path: string) => {
      let current = '';
      tree.set('/', { kind: 'directory', size: 0, modifiedAt: t0, mode: 0o755 });
      for (const part of path.split('/').filter(Boolean)) {
        current += `/${part}`;
        if (!tree.has(current)) tree.set(current, { kind: 'directory', size: 0, modifiedAt: t0 - 86_400_000, mode: 0o755 });
      }
    };
    const file = (path: string, node: Partial<Node> = {}) => {
      dir(parentOf(path) ?? '/');
      const content = node.binary ? undefined : (node.content ?? SAMPLE[nameOf(path)] ?? `# ${nameOf(path)}\n`);
      tree.set(path, {
        kind: 'file',
        size: node.size ?? new TextEncoder().encode(content ?? '').length,
        modifiedAt: node.modifiedAt ?? t0 - 3 * 3_600_000,
        mode: node.mode ?? 0o644,
        ...(content !== undefined ? { content, encoding: node.encoding ?? 'utf8', lineEnding: node.lineEnding ?? 'lf' } : { binary: true }),
      });
    };
    dir('/home/deploy');
    file('/home/deploy/.bashrc', { content: 'export PATH="$HOME/bin:$PATH"\nalias ll="ls -la"\n' });
    const roots = this.world.plans.filter((p) => p.resource.serverId === serverId && p.source.kind === 'files').map((p) => (p.source.kind === 'files' ? p.source.root : '/'));
    for (const root of roots) {
      dir(root);
      if (root === '/var/www') {
        file('/var/www/shop/public/index.php');
        file('/var/www/shop/.env', { mode: 0o600 });
        file('/var/www/shop/composer.json');
        file('/var/www/shop/README.md');
        file('/var/www/shop/resources/css/app.css');
        file('/var/www/shop/public/img/p-1823.jpg', { binary: true, size: 184_220 });
        file('/var/www/shop/storage/logs/laravel.log', { size: 7_340_032, binary: false, content: '' });
        file('/var/www/blog/wp-config.php', { mode: 0o640 });
        file('/var/www/blog/leeme.txt', { encoding: 'latin1', lineEnding: 'crlf' });
        file('/var/www/blog/wp-content/uploads/2026/11/hero.webp', { binary: true, size: 412_008 });
      } else {
        file(`${root}/README.md`);
        file(`${root}/config.yml`, { content: 'name: app\nport: 8080\n' });
        file(`${root}/data.bin`, { binary: true, size: 1_048_576 });
      }
    }
    if (roots.length > 0 || serverId === 'srv-web-01') file('/etc/nginx/nginx.conf');
    // The big log is "too large" for the editor (its size only).
    const log = tree.get('/var/www/shop/storage/logs/laravel.log');
    if (log) {
      delete log.content;
      log.binary = false;
    }
    return tree;
  }

  private node(serverId: string, path: string): Node {
    const n = this.tree(serverId).get(path);
    if (!n) throw connectorError('NotFound', `${path} does not exist`);
    return n;
  }

  private entry(path: string, n: Node, server: MockServer): FileEntryDto {
    return {
      name: nameOf(path),
      path,
      kind: n.kind,
      size: n.kind === 'file' ? n.size : 0,
      modifiedAt: new Date(n.modifiedAt).toISOString(),
      mode: n.mode,
      owner: server.id === 'srv-nas-media' ? 'admin' : 'www-data',
      group: 'www-data',
    };
  }

  private audit(server: MockServer, message: string): void {
    const at = this.now();
    const entry: ActivityDto = { id: (this.world.activity.at(-1)?.id ?? 0) + 1, ts: new Date(at).toISOString(), category: 'files', level: 'info', serverId: server.id, message };
    this.world.activity.push(entry);
    this.invalidate([['activity']]);
  }

  explorer(serverId: string): FileExplorerDto {
    const server = this.server(serverId);
    const access = this.access(server);
    this.tree(serverId);
    const transit = (kind: FileAccessKind): TransitDto | undefined => {
      if (kind === 'sftp') return { encrypted: true, security: 'verified', channel: 'ssh' };
      if (kind === 'ftp') {
        const c = server.accessConfigs.find((a) => a.kind === 'ftp');
        return c?.kind === 'ftp' && c.security === 'plain' ? { encrypted: false, security: 'open', channel: 'plainFtp' } : { encrypted: true, security: 'verified', channel: 'ftps' };
      }
      return undefined;
    };
    const accesses = (['sftp', 'ftp', 'local'] as const)
      .filter((k) => server.accessConfigs.some((a) => a.kind === k))
      .map((kind) => {
        const t = transit(kind);
        return t ? { kind, transit: t } : { kind };
      });
    const places: FilePlaceDto[] = this.world.plans
      .filter((p) => p.resource.serverId === serverId && p.source.kind === 'files')
      .map((p) => ({ kind: 'plan' as const, label: p.name, path: p.source.kind === 'files' ? p.source.root : '/', planId: p.resource.id }));
    // The folder of the `Local` access opens first (SDD §14.12).
    const local = server.accessConfigs.find((a) => a.kind === 'local');
    if (access === 'local' && local?.kind === 'local' && local.folder) {
      places.unshift({ kind: 'folder', label: local.folder.path, path: local.folder.path });
    }
    places.push({ kind: 'home', label: '/home/deploy', path: '/home/deploy' });
    if (this.tree(serverId).has('/var/www') && !places.some((p) => p.path === '/var/www')) places.push({ kind: 'web', label: '/var/www', path: '/var/www' });
    places.push({ kind: 'root', label: '/', path: '/' });
    return { serverId, serverName: server.name, accesses, defaultAccess: access, startPath: places[0]?.path ?? '/', places };
  }

  list(req: FileRefDto): FileListingDto {
    const server = this.server(req.serverId);
    const access = this.access(server, req.access);
    if (req.path.split('/').includes('..')) throw invalid('..');
    const dir = this.node(req.serverId, req.path);
    if (dir.kind !== 'directory') throw connectorError('InvalidInput', `${req.path} is not a folder`);
    const tree = this.tree(req.serverId);
    const prefix = req.path === '/' ? '/' : `${req.path}/`;
    const entries = [...tree.entries()]
      .filter(([p]) => p !== req.path && p.startsWith(prefix) && !p.slice(prefix.length).includes('/'))
      .map(([p, n]) => this.entry(p, n, server))
      .sort((a, b) => (a.kind === 'directory') !== (b.kind === 'directory') ? (a.kind === 'directory' ? -1 : 1) : a.name.localeCompare(b.name, 'es', { sensitivity: 'base' }));
    const parent = parentOf(req.path);
    return { serverId: req.serverId, access, path: req.path, ...(parent ? { parent } : {}), entries };
  }

  createFolder(req: FileRefDto & { name: string }): string {
    checkName(req.name);
    const server = this.server(req.serverId);
    const path = join(req.path, req.name);
    const tree = this.tree(req.serverId);
    if (tree.has(path)) throw connectorError('Conflict', `${path} already exists`);
    tree.set(path, { kind: 'directory', size: 0, modifiedAt: this.now(), mode: 0o755 });
    this.audit(server, `Carpeta creada en ${server.name}: ${path}`);
    return path;
  }

  rename(req: FileRefDto & { newName: string }): string {
    checkName(req.newName);
    const server = this.server(req.serverId);
    const tree = this.tree(req.serverId);
    this.node(req.serverId, req.path);
    const to = join(parentOf(req.path) ?? '/', req.newName);
    if (to === req.path) return to;
    if (tree.has(to)) throw connectorError('Conflict', `${to} already exists`);
    for (const [p, n] of [...tree.entries()]) {
      if (p === req.path || p.startsWith(`${req.path}/`)) {
        tree.delete(p);
        tree.set(to + p.slice(req.path.length), n);
      }
    }
    this.audit(server, `Renombrado en ${server.name}: ${req.path} → ${req.newName}`);
    return to;
  }

  private covers(serverId: string, paths: readonly string[]): FileCoverDto[] {
    const out: FileCoverDto[] = [];
    for (const plan of this.world.plans) {
      if (plan.resource.serverId !== serverId || plan.source.kind !== 'files') continue;
      const root = plan.source.root;
      if (!paths.some((p) => p === root || p.startsWith(`${root}/`) || root === '/')) continue;
      const latest = plan.versions.find((v) => v.status === 'available');
      out.push({ planId: plan.resource.id, planName: plan.name, root, ...(latest ? { versionId: latest.id, versionAt: latest.createdAt } : {}) });
    }
    return out;
  }

  previewDelete(req: { serverId: string; paths: string[] }): DeletePreviewDto {
    const tree = this.tree(req.serverId);
    let files = 0;
    let dirs = 0;
    let bytes = 0;
    for (const path of req.paths) {
      for (const [p, n] of tree) {
        if (p !== path && !p.startsWith(`${path}/`)) continue;
        if (n.kind === 'directory') dirs++;
        else {
          files++;
          bytes += n.size;
        }
      }
    }
    return { files, dirs, bytes, truncated: false, covered: this.covers(req.serverId, req.paths) };
  }

  open(req: FileRefDto): TextFileDto {
    const n = this.node(req.serverId, req.path);
    const name = nameOf(req.path);
    if (n.kind === 'directory') throw connectorError('InvalidInput', `${req.path} is a folder`);
    if (n.size > MOCK_TEXT_LIMIT) return { kind: 'tooLarge', path: req.path, name, size: n.size, limit: MOCK_TEXT_LIMIT };
    if (n.binary || n.content === undefined) return { kind: 'binary', path: req.path, name, size: n.size, secretLike: isSecretLike(name) };
    return {
      kind: 'text',
      path: req.path,
      name,
      content: n.content,
      encoding: n.encoding ?? 'utf8',
      lineEnding: n.lineEnding ?? 'lf',
      bom: false,
      stamp: this.stamp(n),
      secretLike: isSecretLike(name),
    };
  }

  private stamp(n: Node): FileStampDto {
    return { size: n.size, modifiedAt: new Date(n.modifiedAt).toISOString(), sha256: hash(n.content ?? String(n.size)) };
  }

  save(req: SaveTextFileRequestDto): SaveOutcomeDto {
    const server = this.server(req.serverId);
    const tree = this.tree(req.serverId);
    const current = tree.get(req.path);
    if (!req.force) {
      const changed = req.expected ? !current || current.kind !== 'file' || this.stamp(current).sha256 !== req.expected.sha256 || current.size !== req.expected.size : current !== undefined;
      if (changed) return current?.kind === 'file' ? { outcome: 'conflict', current: this.stamp(current) } : { outcome: 'conflict' };
    }
    if (req.encoding === 'latin1' && [...req.content].some((c) => (c.codePointAt(0) ?? 0) > 0xff)) {
      throw invalid('latin1');
    }
    const size = new TextEncoder().encode(req.content).length;
    const node: Node = { kind: 'file', size, modifiedAt: this.now(), mode: current?.mode ?? 0o644, content: req.content, encoding: req.encoding, lineEnding: req.lineEnding };
    tree.set(req.path, node);
    if (nameOf(req.path) === ARKAIGNORE || nameOf(req.path) === '.gitignore') setMockIgnoreFile(req.serverId, req.path, req.content, this.now());
    this.audit(server, `Editado en ${server.name}: ${req.path} (${size} B)`);
    return { outcome: 'saved', stamp: this.stamp(node) };
  }

  /** `WriteIgnoreFile`: the `.arkaignore` of a folder, with the conflict check of `save`. */
  writeIgnore(req: WriteIgnoreFileRequestDto): SaveOutcomeDto {
    const server = this.server(req.serverId);
    const tree = this.tree(req.serverId);
    const dir = req.dir.replace(/\/+$/, '') || '/';
    if (dir.split('/').includes('..')) throw invalid('..');
    const path = join(dir, ARKAIGNORE);
    const current = tree.get(path);
    if (!req.force) {
      const changed = req.expected ? !current || current.kind !== 'file' || this.stamp(current).sha256 !== req.expected.sha256 || current.size !== req.expected.size : current !== undefined;
      if (changed) return current?.kind === 'file' ? { outcome: 'conflict', current: this.stamp(current) } : { outcome: 'conflict' };
    }
    let content = req.content.replace(/\r\n/g, '\n');
    if (content && !content.endsWith('\n')) content += '\n';
    const size = new TextEncoder().encode(content).length;
    if (size > IGNORE_MAX_BYTES) throw invalid('larger than 256 KB');
    // The wizard browses folders the explorer has not seen yet.
    let folder = '';
    for (const part of dir.split('/').filter(Boolean)) {
      folder += `/${part}`;
      if (!tree.has(folder)) tree.set(folder, { kind: 'directory', size: 0, modifiedAt: this.now(), mode: 0o755 });
    }
    const node: Node = { kind: 'file', size, modifiedAt: this.now(), mode: current?.mode ?? 0o644, content, encoding: 'utf8', lineEnding: 'lf' };
    tree.set(path, node);
    setMockIgnoreFile(req.serverId, path, content, this.now());
    const rules = parseIgnore(content).rules.length;
    this.audit(server, `Guardado en ${server.name}: ${path} (${rules} ${rules === 1 ? 'regla' : 'reglas'})`);
    this.invalidate([['fileSelection'], ['browse']]);
    return { outcome: 'saved', stamp: this.stamp(node) };
  }

  /** Someone else changes a file on the server (e2e: the save conflict). */
  touch(serverId: string, path: string, content: string): void {
    const n = this.node(serverId, path);
    n.content = content;
    n.size = new TextEncoder().encode(content).length;
    n.modifiedAt = this.now() + 1_000;
  }

  previewUpload(req: { serverId: string; remoteDir: string; localPaths: string[] }): UploadPreviewDto {
    const tree = this.tree(req.serverId);
    return {
      remoteDir: req.remoteDir,
      items: req.localPaths.map((localPath) => {
        const name = nameOf(localPath.replace(/\\/g, '/'));
        const isDir = !name.includes('.');
        return { localPath, name, isDir, size: isDir ? 3 * 240_000 : 48_000 + name.length * 1_000, files: isDir ? 3 : 1, exists: tree.has(join(req.remoteDir, name)) };
      }),
    };
  }

  private enqueue(serverId: string, kind: TransferDto['kind'], label: string, from: string, to: string, total: number, items: number, apply: () => void): string {
    const server = this.server(serverId);
    const id = `tr-${++this.seq}`;
    this.jobs.push({
      dto: { id, serverId, serverName: server.name, kind, label, from, to, state: 'queued', bytesDone: 0, bytesTotal: total, itemsDone: 0, itemsTotal: items, throughputBps: 0, transient: false, attempts: 0, createdAt: new Date(this.now()).toISOString() },
      apply,
    });
    this.dirty = true;
    return id;
  }

  enqueueUpload(req: EnqueueUploadRequestDto): string[] {
    const preview = this.previewUpload({ serverId: req.serverId, remoteDir: req.remoteDir, localPaths: req.items.map((i) => i.localPath) });
    const server = this.server(req.serverId);
    return preview.items.map((item, i) => {
      const conflict = req.items[i]?.conflict ?? 'keepBoth';
      const tree = this.tree(req.serverId);
      let target = join(req.remoteDir, item.name);
      if (item.exists && conflict === 'keepBoth') {
        for (let n = 1; tree.has(target); n++) target = join(req.remoteDir, keepBoth(item.name, n));
      }
      const skip = item.exists && conflict === 'skip';
      return this.enqueue(req.serverId, 'upload', item.name, item.localPath, target, skip ? 0 : item.size, skip ? 0 : item.files, () => {
        if (skip) return;
        const now = this.now();
        if (item.isDir) {
          tree.set(target, { kind: 'directory', size: 0, modifiedAt: now, mode: 0o755 });
          for (let f = 1; f <= item.files; f++) tree.set(`${target}/foto-${f}.jpg`, { kind: 'file', size: item.size / item.files, modifiedAt: now, mode: 0o644, binary: true });
        } else {
          tree.set(target, { kind: 'file', size: item.size, modifiedAt: now, mode: 0o644, content: `Subido desde ${item.localPath}\n` });
        }
        this.audit(server, `Subido a ${server.name}: ${target} (${item.size} B, ${item.files} ${item.files === 1 ? 'fichero' : 'ficheros'})`);
        this.invalidate([['files', 'list', req.serverId]]);
      });
    });
  }

  enqueueDownload(req: EnqueueDownloadRequestDto): string[] {
    return req.paths.map((path) => {
      const preview = this.previewDelete({ serverId: req.serverId, paths: [path] });
      return this.enqueue(req.serverId, 'download', nameOf(path), path, `${req.localDir}/${nameOf(path)}`, preview.bytes, Math.max(1, preview.files), () => {});
    });
  }

  delete(req: { serverId: string; paths: string[] }): string {
    const server = this.server(req.serverId);
    const preview = this.previewDelete(req);
    const label = req.paths.length === 1 ? nameOf(req.paths[0] ?? '') : `${req.paths.length} elementos`;
    return this.enqueue(req.serverId, 'delete', label, parentOf(req.paths[0] ?? '/') ?? '/', '', preview.bytes, preview.files + preview.dirs, () => {
      const tree = this.tree(req.serverId);
      for (const path of req.paths) for (const p of [...tree.keys()]) if (p === path || p.startsWith(`${path}/`)) tree.delete(p);
      this.audit(server, `Eliminado en ${server.name}: ${req.paths.join(', ')} (${preview.files} ficheros y ${preview.dirs} carpetas, ${preview.bytes} B)`);
      this.invalidate([['files', 'list', req.serverId]]);
    });
  }

  list_transfers(): TransferDto[] {
    const rank = (s: TransferDto['state']) => (s === 'running' ? 0 : s === 'queued' ? 1 : 2);
    return this.jobs.map((j) => ({ ...j.dto })).sort((a, b) => rank(a.state) - rank(b.state));
  }

  cancel(id: string): boolean {
    const job = this.jobs.find((j) => j.dto.id === id);
    if (!job || ['succeeded', 'failed', 'cancelled'].includes(job.dto.state)) return false;
    job.dto = { ...job.dto, state: 'cancelled', throughputBps: 0, finishedAt: new Date(this.now()).toISOString() };
    delete job.dto.etaS;
    this.dirty = true;
    return true;
  }

  retry(id: string): void {
    const job = this.jobs.find((j) => j.dto.id === id);
    if (!job || !['failed', 'cancelled'].includes(job.dto.state)) throw invalid('not retriable');
    job.dto = { ...job.dto, state: 'queued', transient: false };
    delete job.dto.error;
    delete job.dto.finishedAt;
    this.dirty = true;
  }

  clear(): void {
    this.jobs = this.jobs.filter((j) => !['succeeded', 'failed', 'cancelled'].includes(j.dto.state));
    this.dirty = true;
  }

  /** 10 Hz: 2 running jobs per server, synthetic throughput. */
  tick(dtMs: number): void {
    const running = new Map<string, number>();
    for (const j of this.jobs) if (j.dto.state === 'running') running.set(j.dto.serverId, (running.get(j.dto.serverId) ?? 0) + 1);
    for (const j of this.jobs) {
      const d = j.dto;
      if (d.state === 'queued' && (running.get(d.serverId) ?? 0) < 2) {
        j.dto = { ...d, state: 'running', attempts: d.attempts + 1 };
        running.set(d.serverId, (running.get(d.serverId) ?? 0) + 1);
        this.dirty = true;
        continue;
      }
      if (d.state !== 'running') continue;
      const total = d.bytesTotal ?? 0;
      // Every job takes ~3 s, so the queue is visible (a deletion is quicker).
      const step = d.kind === 'delete' ? Math.max(1, Math.ceil((total * dtMs) / 800)) : Math.max(1, Math.ceil((total * dtMs) / 3_000));
      const bytesDone = Math.min(total, d.bytesDone + step);
      const items = d.itemsTotal ?? 1;
      const itemsDone = total === 0 ? items : Math.min(items, Math.floor((bytesDone / total) * items));
      if (bytesDone >= total) {
        j.dto = { ...d, state: 'succeeded', bytesDone: total, itemsDone: items, throughputBps: 0, finishedAt: new Date(this.now()).toISOString() };
        delete j.dto.etaS;
        delete j.dto.currentItem;
        j.apply();
      } else {
        const bps = Math.round((step * 1000) / Math.max(1, dtMs));
        j.dto = { ...d, bytesDone, itemsDone, throughputBps: bps, etaS: Math.ceil((total - bytesDone) / Math.max(1, bps)), currentItem: d.label };
      }
      this.dirty = true;
    }
    if (this.dirty) {
      this.dirty = false;
      this.transfers.emit(this.list_transfers());
    }
  }

  versions(req: { serverId: string; path: string }): FileVersionsDto {
    const plans = this.covers(req.serverId, [req.path]);
    const versions: FileVersionsDto['versions'] = [];
    const n = this.tree(req.serverId).get(req.path);
    for (const cover of plans) {
      const plan = this.world.plans.find((p) => p.resource.id === cover.planId);
      const available = (plan?.versions ?? []).filter((v) => v.status === 'available').slice(0, 8);
      available.forEach((v, i) => {
        const size = Math.max(1, (n?.size ?? 1000) - Math.floor(i / 3) * 37);
        versions.push({ versionId: v.id, planId: cover.planId, planName: cover.planName, createdAt: v.createdAt, size, sha256: hash(`${req.path}:${Math.floor(i / 3)}`), modifiedAt: v.createdAt, changed: false });
      });
    }
    versions.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
    versions.forEach((v, i) => {
      const older = versions[i + 1];
      v.changed = !older || older.sha256 !== v.sha256;
    });
    return { path: req.path, plans, versions, withoutIndex: 0 };
  }

  readVersion(req: { versionId: string; path: string }, serverId: string): TextFileDto {
    const current = this.open({ serverId, access: 'sftp', path: req.path });
    if (current.kind !== 'text') return current;
    const older = current.content.replace(/\n$/, '').split('\n');
    // An older copy: one line less and one changed.
    const lines = older.slice(0, Math.max(1, older.length - 1));
    if (lines.length > 1) lines[1] = `${lines[1] ?? ''} // versión anterior`;
    return { ...current, content: `${lines.join('\n')}\n` };
  }

  serverOfVersion(versionId: string): string {
    return this.world.plans.find((p) => p.versions.some((v) => v.id === versionId))?.resource.serverId ?? '';
  }
}
