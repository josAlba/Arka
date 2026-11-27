/**
 * Mock of the terminal (SDD §14.11): a fake shell per session that echoes what is typed,
 * answers a few commands (`ls`, `pwd`, `cd`, `echo`, `git status`, `colors`…), ends with
 * `exit` and simulates a dropped connection with `disconnect`. Availability follows the
 * accesses of the world, like `ListTerminalTargets`.
 */
import { BackendError } from '../errors';
import type {
  OpenTerminalRequestDto,
  TerminalEndDto,
  TerminalOpenedDto,
  TerminalStreams,
  TerminalTargetDto,
} from '../contracts-terminal';
import type { MockServer, MockWorld } from './world';

const ESC = '\u001b';
const RESET = `${ESC}[0m`;
const rgb = (r: number, g: number, b: number) => `${ESC}[38;2;${r};${g};${b}m`;
const GREEN = rgb(52, 211, 153);
const BLUE = rgb(96, 165, 250);
const DIM = rgb(104, 112, 131);
const AMBER = rgb(251, 191, 36);

/** A fake file tree: folder → entries (a trailing `/` is a folder). */
const TREE: Record<string, string[]> = {
  '/': ['etc/', 'home/', 'srv/', 'tmp/', 'var/'],
  '/var': ['backups/', 'log/', 'www/'],
  '/var/www': ['shop/', 'blog/'],
  '/var/www/shop': ['.git/', 'app/', 'config/', 'public/', 'composer.json', 'README.md'],
  '/var/www/blog': ['wp-content/', 'wp-config.php', 'index.php'],
  '/var/log': ['nginx/', 'syslog', 'auth.log'],
  '/home': ['deploy/'],
  '/home/deploy': ['.ssh/', 'scripts/', 'notes.txt'],
  '/srv': ['app/'],
  '/etc': ['nginx/', 'hosts', 'os-release'],
  '/tmp': [],
};

function availability(server: MockServer): Pick<TerminalTargetDto, 'kind' | 'unavailable'> {
  const kinds = server.accessConfigs;
  if (kinds.some((a) => a.kind === 'local')) return { kind: 'local', unavailable: null };
  const sftp = kinds.find((a) => a.kind === 'sftp');
  if (sftp && sftp.kind === 'sftp') return sftp.hostKey ? { kind: 'ssh', unavailable: null } : { kind: null, unavailable: 'hostKeyUnknown' };
  if (kinds.some((a) => a.kind === 'ftp')) return { kind: null, unavailable: 'ftpOnly' };
  if (kinds.some((a) => a.kind === 'mysql' || a.kind === 'postgres')) return { kind: null, unavailable: 'databaseOnly' };
  return { kind: null, unavailable: 'noShell' };
}

function normalize(path: string): string {
  const parts: string[] = [];
  for (const p of path.split('/')) {
    if (!p || p === '.') continue;
    if (p === '..') parts.pop();
    else parts.push(p);
  }
  return `/${parts.join('/')}`;
}

class FakeShell {
  private line = '';
  private cwd: string;
  private closed = false;
  readonly user: string;
  readonly host: string;
  private readonly home: string;
  cols: number;
  rows: number;

  constructor(
    private readonly streams: TerminalStreams,
    server: MockServer,
    local: boolean,
    cwd: string | null,
    size: { cols: number; rows: number },
    private readonly onEnd: () => void,
  ) {
    const sftp = server.accessConfigs.find((a) => a.kind === 'sftp');
    this.user = local ? 'ana' : sftp && sftp.kind === 'sftp' ? sftp.user : 'deploy';
    this.host = local ? 'mac-mini' : server.name;
    this.home = local ? '/Users/ana' : `/home/${this.user}`;
    this.cwd = cwd ? normalize(cwd) : this.home;
    this.cols = size.cols;
    this.rows = size.rows;
  }

  get ended(): boolean {
    return this.closed;
  }

  start(): void {
    this.print(`${DIM}Linux ${this.host} 6.8.0-49-generic x86_64 · ${this.cols}×${this.rows}${RESET}\r\n`);
    this.print(`${DIM}Escribe ${RESET}help${DIM} para ver los comandos de esta terminal de prueba.${RESET}\r\n\r\n`);
    this.prompt();
  }

  private print(text: string): void {
    if (!this.closed) this.streams.output(new TextEncoder().encode(text));
  }

  private shortCwd(): string {
    return this.cwd === this.home ? '~' : this.cwd.startsWith(`${this.home}/`) ? `~${this.cwd.slice(this.home.length)}` : this.cwd;
  }

  private prompt(): void {
    this.print(`${GREEN}${this.user}@${this.host}${RESET}:${BLUE}${this.shortCwd()}${RESET}$ `);
  }

  write(data: string): void {
    if (this.closed) throw new BackendError('not_found', 'errors.notFound', 'terminal not found');
    for (const ch of data) {
      if (ch === '\r' || ch === '\n') {
        this.print('\r\n');
        const line = this.line;
        this.line = '';
        this.run(line.trim());
        if (!this.closed) this.prompt();
      } else if (ch === '\u007f' || ch === '\b') {
        if (this.line.length > 0) {
          this.line = this.line.slice(0, -1);
          this.print('\b \b');
        }
      } else if (ch === '\u0003') {
        this.line = '';
        this.print('^C\r\n');
        this.prompt();
      } else if (ch === '\u000c') {
        this.print(`${ESC}[2J${ESC}[H`);
        this.prompt();
        this.print(this.line);
      } else if (ch >= ' ') {
        this.line += ch;
        this.print(ch);
      }
    }
  }

  private run(line: string): void {
    if (!line) return;
    const [cmd = '', ...args] = line.split(/\s+/);
    const out = (text: string) => this.print(`${text.replace(/\n/g, '\r\n')}\r\n`);
    switch (cmd) {
      case 'help':
        out('Comandos: ls, pwd, cd, echo, whoami, uname, date, git status, colors, clear, disconnect, exit');
        return;
      case 'pwd':
        out(this.cwd);
        return;
      case 'whoami':
        out(this.user);
        return;
      case 'uname':
        out(`Linux ${this.host} 6.8.0-49-generic #49-Ubuntu SMP x86_64 GNU/Linux`);
        return;
      case 'date':
        out(new Date().toString());
        return;
      case 'echo':
        out(args.join(' '));
        return;
      case 'stty':
        out(`${this.rows} ${this.cols}`);
        return;
      case 'clear':
        this.print(`${ESC}[2J${ESC}[H`);
        return;
      case 'cd': {
        const target = args[0] ? (args[0].startsWith('/') ? args[0] : `${this.cwd}/${args[0]}`) : this.home;
        const next = normalize(target.replace(/^~/, this.home));
        if (TREE[next] || next === this.home) this.cwd = next;
        else out(`bash: cd: ${args[0] ?? ''}: No such file or directory`);
        return;
      }
      case 'ls': {
        const entries = TREE[this.cwd] ?? ['notes.txt'];
        const shown = args.includes('-a') || args.includes('-la') ? entries : entries.filter((e) => !e.startsWith('.'));
        out(shown.map((e) => (e.endsWith('/') ? `${BLUE}${e.slice(0, -1)}${RESET}` : e)).join('  '));
        return;
      }
      case 'git':
        if (args[0] === 'status') {
          if (!(TREE[this.cwd] ?? []).includes('.git/')) {
            out('fatal: not a git repository (or any of the parent directories): .git');
            return;
          }
          out(`On branch ${GREEN}main${RESET}\nYour branch is up to date with 'origin/main'.\n\nChanges not staged for commit:\n\t${AMBER}modified:   config/app.php${RESET}`);
          return;
        }
        out(`git: '${args[0] ?? ''}' is not a git command in this mock.`);
        return;
      case 'colors': {
        let bar = '';
        for (let i = 0; i < Math.min(64, this.cols - 2); i++) {
          const h = (i / 64) * 360;
          const [r, g, b] = hsl(h);
          bar += `${ESC}[48;2;${r};${g};${b}m ${RESET}`;
        }
        out(`${bar}\ntruecolor ✓`);
        return;
      }
      case 'exit':
        this.end({ reason: 'exited', code: Number(args[0] ?? 0) || 0, message: null });
        return;
      case 'disconnect':
        this.print(`${DIM}Connection to ${this.host} closed by remote host.${RESET}\r\n`);
        this.end({ reason: 'lost', code: null, message: `the connection to ${this.host} was lost` });
        return;
      default:
        out(`bash: ${cmd}: command not found`);
    }
  }

  end(end: TerminalEndDto): void {
    if (this.closed) return;
    this.closed = true;
    this.onEnd();
    this.streams.ended(end);
  }
}

function hsl(h: number): [number, number, number] {
  const f = (n: number) => {
    const k = (n + h / 30) % 12;
    return Math.round(255 * (0.55 - 0.45 * Math.max(-1, Math.min(k - 3, 9 - k, 1))));
  };
  return [f(0), f(8), f(4)];
}

export class MockTerminal {
  private readonly sessions = new Map<string, FakeShell>();
  private seq = 0;

  constructor(private readonly world: MockWorld) {}

  targets(): TerminalTargetDto[] {
    return this.world.servers.map((s) => ({ serverId: s.id, ...availability(s) }));
  }

  get openCount(): number {
    return this.sessions.size;
  }

  open(req: OpenTerminalRequestDto, streams: TerminalStreams, now: number): TerminalOpenedDto {
    const server = this.world.servers.find((s) => s.id === req.serverId);
    if (!server) throw new BackendError('server_not_found', 'errors.notFound', `server '${req.serverId}' not found`);
    const { kind, unavailable } = availability(server);
    if (!kind) throw new BackendError('connector', 'errors.connector', `connector error ${unavailable ?? 'unsupported'}`);
    if (server.health === 'offline') throw new BackendError('connector', 'errors.connector', `connector error Network: ${server.host} is not reachable`);
    if (this.sessions.size >= 16) throw new BackendError('unavailable', 'errors.unavailable', 'too many terminals open');
    const terminalId = `term-mock-${++this.seq}`;
    const shell = new FakeShell(streams, server, kind === 'local', req.cwd ?? null, req, () => this.sessions.delete(terminalId));
    this.sessions.set(terminalId, shell);
    // The banner arrives after `open` resolves, like the first bytes of a real shell.
    setTimeout(() => shell.start(), 0);
    return { terminalId, serverId: server.id, serverName: server.name, kind, cwd: req.cwd ?? null, openedAt: new Date(now).toISOString() };
  }

  write(terminalId: string, data: string): void {
    const shell = this.sessions.get(terminalId);
    if (!shell) throw new BackendError('not_found', 'errors.notFound', `terminal '${terminalId}' not found`);
    shell.write(data);
  }

  resize(terminalId: string, cols: number, rows: number): void {
    const shell = this.sessions.get(terminalId);
    if (!shell) throw new BackendError('not_found', 'errors.notFound', `terminal '${terminalId}' not found`);
    shell.cols = cols;
    shell.rows = rows;
  }

  close(terminalId: string): void {
    this.sessions.get(terminalId)?.end({ reason: 'exited', code: null, message: null });
  }

  closeAll(): void {
    for (const id of [...this.sessions.keys()]) this.close(id);
  }
}
