/**
 * The server wizard (SDD §14.4) as pure data: the draft, the steps it shows, what each step
 * validates, the values it deduces and how an access reuses what the server already has.
 *
 * The draft keeps the accesses as last saved (`saved`) apart from the one being configured
 * (`current`): a save point writes `saved` plus, when it is the moment, `current`. Closing the
 * wizard never loses what was saved, and never saves a half-typed access.
 *
 * A database tunnel through the server itself logs in with the SFTP access of the server. When
 * the server has none yet, the SSH login typed in the tunnel step becomes that SFTP access
 * (`tunnelAsSftp`): it is typed once and the server gains file copies and the terminal with it.
 */
import type { ServerDto, SftpLoginDto } from '@/lib/contracts';
import { serverDraft, type AppearanceDraft } from '../../model/appearance';
import {
  emptyAccess,
  emptyTunnel,
  formFromServer,
  isDatabase,
  loginLender,
  sftpLoginOf,
  tunnelOn,
  usesSftpLogin,
  withTunnelMode,
  type AccessForm,
  type FormAccessKind,
  type ServerForm,
  type TunnelForm,
} from '../../model/form';
import { validateServerForm, type AccessIssues, type ServerFormErrors } from '../../model/validation';

/** What the "¿Qué quieres configurar?" cards offer: the accesses, and SQLite (read over SFTP or locally). */
export type WizardChoice = FormAccessKind | 'sqlite';

/** The steps of one access. */
export type AccessStepId = 'connection' | 'security' | 'reach' | 'ssh' | 'jump' | 'database' | 'folder' | 'test';
export type StepId = 'server' | 'kind' | AccessStepId | 'done';

export interface ServerFields {
  name: string;
  host: string;
  /** `null` = "Sin grupo". */
  groupId: string | null;
}

export interface WizardDraft {
  server: ServerFields;
  appearance: AppearanceDraft;
  /** The accesses as last saved (all of them when editing a server). */
  saved: AccessForm[];
  /** The access being configured: a new one, or a copy of a saved one. */
  current: AccessForm | null;
  /** A database tunnel through the server saves its SSH login as the SFTP access of the server. */
  tunnelAsSftp: boolean;
  /** The SQLite card started this access (its files are read over SFTP or from this computer). */
  sqlite: boolean;
}

/** The cards of the "¿Qué quieres configurar?" step, in their groups. */
export const CHOICE_GROUPS: readonly { id: 'files' | 'databases' | 'containers'; choices: readonly WizardChoice[] }[] = [
  { id: 'files', choices: ['sftp', 'ftp', 'local'] },
  { id: 'databases', choices: ['mysql', 'postgres', 'mongo', 'redis', 'sqlite'] },
  { id: 'containers', choices: ['docker'] },
];

const LOCAL_HOSTS = new Set(['localhost', '127.0.0.1', '::1', '[::1]']);

/** The server is this computer. */
export function isLocalHost(host: string): boolean {
  return LOCAL_HOSTS.has(host.trim().toLowerCase());
}

export function emptyDraft(): WizardDraft {
  return {
    server: { name: '', host: '', groupId: null },
    appearance: { color: null, icon: null },
    saved: [],
    current: null,
    tunnelAsSftp: true,
    sqlite: false,
  };
}

export function draftFromServer(server: ServerDto): WizardDraft {
  const form = formFromServer(server);
  return {
    ...emptyDraft(),
    server: { name: form.name, host: form.host, groupId: form.groupId ?? null },
    appearance: serverDraft(server),
    saved: form.accesses,
  };
}

export function savedSftp(d: Pick<WizardDraft, 'saved'>): AccessForm | undefined {
  return d.saved.find((a) => a.kind === 'sftp');
}

/** The current access edits one that is already saved. */
export function editsSaved(d: WizardDraft): boolean {
  return d.current !== null && d.saved.some((a) => a.kind === d.current?.kind);
}

/** The server form with these accesses. */
export function formOf(d: WizardDraft, accesses: AccessForm[]): ServerForm {
  return { name: d.server.name, host: d.server.host, groupId: d.server.groupId, accesses };
}

/** The saved accesses with `a` in its place (replacing the saved one of its kind). */
function withAccess(saved: AccessForm[], a: AccessForm): AccessForm[] {
  return saved.some((x) => x.kind === a.kind) ? saved.map((x) => (x.kind === a.kind ? a : x)) : [...saved, a];
}

// ---------------------------------------------------------------------------------------------
// Reuse: the SSH login of a tunnel saved as the SFTP access
// ---------------------------------------------------------------------------------------------

/** The current access is a database tunnel through the server whose SSH login becomes the SFTP access. */
export function derivesSftp(d: WizardDraft): boolean {
  const a = d.current;
  return (
    a !== null &&
    isDatabase(a.kind) &&
    a.tunnel.mode === 'server' &&
    !a.tunnel.useSftp &&
    d.tunnelAsSftp &&
    !savedSftp(d)
  );
}

/** The SFTP access a tunnel login describes: the same SSH host (the server), port, user and key. */
export function sftpFromTunnel(t: TunnelForm): AccessForm {
  return {
    ...emptyAccess('sftp'),
    port: t.port,
    user: t.user,
    auth: t.auth,
    password: t.password,
    privateKeyPath: t.privateKeyPath,
    passphrase: t.passphrase,
    ...(t.hostKey ? { hostKey: t.hostKey } : {}),
  };
}

/** A tunnel that logs in with the SFTP access (its own login fields back to their defaults). */
function borrowingTunnel(t: TunnelForm): TunnelForm {
  return { ...emptyTunnel(), mode: 'server', useSftp: true, dbHost: t.dbHost };
}

export interface Effective {
  /** Every access the server will have, as they are saved. */
  accesses: AccessForm[];
  /** The current access as it is saved (a derived tunnel borrows the SFTP login). */
  current: AccessForm | null;
}

/**
 * What a save point writes:
 * - `saved`: only what is already saved (server fields, appearance, removing an access);
 * - `ssh`: plus the SFTP access the current tunnel describes ("Probar SSH");
 * - `all`: plus the current access.
 */
export function effective(d: WizardDraft, scope: 'saved' | 'ssh' | 'all'): Effective {
  if (scope === 'saved' || !d.current) return { accesses: d.saved, current: d.current };
  const derived = derivesSftp(d);
  const sftp = derived ? sftpFromTunnel(d.current.tunnel) : null;
  const base = sftp ? [...d.saved, sftp] : d.saved;
  if (scope === 'ssh') return { accesses: base, current: d.current };
  const current = sftp ? { ...d.current, tunnel: borrowingTunnel(d.current.tunnel) } : d.current;
  return { accesses: withAccess(base, current), current };
}

/**
 * After a save point: what it wrote is now `saved`, and the current access (if it stays open)
 * borrows the SFTP access it created.
 */
export function afterSave(d: WizardDraft, written: Effective, keepCurrent: boolean): WizardDraft {
  const current = keepCurrent && d.current ? (written.accesses.some((a) => a.kind === 'sftp') && derivesSftp(d) ? { ...d.current, tunnel: borrowingTunnel(d.current.tunnel) } : d.current) : null;
  return { ...d, saved: written.accesses, current, ...(keepCurrent ? {} : { sqlite: false }) };
}

/** The SFTP login a tunnel borrows, as the test of an unsaved access needs it. */
export function sftpLoginFor(d: WizardDraft): SftpLoginDto | undefined {
  const { accesses } = effective(d, 'all');
  return sftpLoginOf(formOf(d, accesses));
}

// ---------------------------------------------------------------------------------------------
// Starting an access: the values Arka can deduce
// ---------------------------------------------------------------------------------------------

/** The user of the SSH logins the server already has (SFTP, Docker or a tunnel of its own). */
function sshUser(saved: AccessForm[]): string {
  const sftp = saved.find((a) => a.kind === 'sftp');
  if (sftp?.user.trim()) return sftp.user;
  const docker = saved.find((a) => a.kind === 'docker' && a.docker.via === 'ssh' && a.user.trim());
  if (docker) return docker.user;
  const tunnel = saved.find((a) => isDatabase(a.kind) && tunnelOn(a.tunnel) && !usesSftpLogin(a.tunnel) && a.tunnel.user.trim());
  return tunnel?.tunnel.user ?? '';
}

/** How the "¿Qué quieres configurar?" card of a choice looks: new, already configured, or covered by another access. */
export type ChoiceState = 'new' | 'configured' | 'covered';

export function choiceState(d: WizardDraft, choice: WizardChoice): ChoiceState {
  if (choice === 'sqlite') return d.saved.some((a) => a.kind === 'sftp' || a.kind === 'local') ? 'covered' : 'new';
  return d.saved.some((a) => a.kind === choice) ? 'configured' : 'new';
}

/** Opens a saved access with its values. */
export function editAccess(d: WizardDraft, kind: FormAccessKind): WizardDraft {
  const a = d.saved.find((x) => x.kind === kind);
  return a ? { ...d, current: { ...a }, sqlite: false, tunnelAsSftp: true } : d;
}

/**
 * Starts the access of a card with everything Arka can deduce: the port of the protocol, the
 * user of the previous SSH login, the SFTP access for a tunnel or Docker, the SFTP (or FTP) login
 * for a database, FTP or Redis that can share it, and this computer for local servers.
 */
export function startAccess(d: WizardDraft, choice: WizardChoice): WizardDraft {
  const local = isLocalHost(d.server.host);
  if (choice === 'sqlite') {
    const kind = local ? 'local' : 'sftp';
    const started = d.saved.some((a) => a.kind === kind) ? editAccess(d, kind) : startAccess(d, kind);
    return { ...started, sqlite: true };
  }
  if (d.saved.some((a) => a.kind === choice)) return editAccess(d, choice);
  const sftp = savedSftp(d);
  const lender = loginLender(formOf(d, d.saved), choice);
  let a: AccessForm = { ...emptyAccess(choice), loginFrom: lender?.kind === 'sftp' || lender?.kind === 'ftp' ? lender.kind : null };
  switch (choice) {
    case 'sftp':
      a = { ...a, user: d.saved.find((x) => x.kind === 'ftp' && !x.loginFrom)?.user ?? sshUser(d.saved) };
      break;
    case 'ftp':
      if (!a.loginFrom) a = { ...a, user: sftp?.user ?? '' };
      break;
    case 'docker':
      a = {
        ...a,
        user: sshUser(d.saved),
        docker: { ...a.docker, via: local ? 'local' : sftp ? 'sftp' : 'ssh' },
      };
      break;
    case 'redis':
      a = { ...a, redisCopy: sftp && !local ? 'ssh' : 'network' };
      break;
    case 'mysql':
    case 'postgres':
    case 'mongo': {
      // Through the server itself when it already has SFTP (the usual: the database only
      // listens inside); directly otherwise (the reach step explains both).
      const tunnel = sftp && !local ? withTunnelMode(emptyTunnel(), 'server', true) : emptyTunnel();
      a = { ...a, tunnel: { ...tunnel, user: tunnel.useSftp ? '' : sshUser(d.saved) } };
      break;
    }
    case 'local':
      break;
  }
  return { ...d, current: a, sqlite: false, tunnelAsSftp: true };
}

/** Turning the tunnel on, off or to a bastion, keeping the SSH user deduced. */
export function setTunnelMode(d: WizardDraft, mode: TunnelForm['mode']): WizardDraft {
  const a = d.current;
  if (!a) return d;
  const next = withTunnelMode(a.tunnel, mode, Boolean(savedSftp(d)));
  const user = next.user || (next.useSftp ? '' : sshUser(d.saved));
  return { ...d, current: { ...a, tunnel: { ...next, user } } };
}

// ---------------------------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------------------------

/** The steps of one access, in order (each ends with "Probar"). */
export function accessSteps(a: AccessForm): AccessStepId[] {
  switch (a.kind) {
    case 'sftp':
      return ['connection', 'jump', 'test'];
    case 'redis':
    case 'docker':
      return ['connection', 'test'];
    case 'ftp':
      return ['connection', 'security', 'test'];
    case 'local':
      return ['folder', 'test'];
    case 'mysql':
    case 'postgres':
    case 'mongo':
      return ['reach', ...(tunnelOn(a.tunnel) ? (['ssh'] as const) : []), 'database', 'test'];
  }
}

/** Every step the wizard shows now: the server, the choice, the steps of the current access and the end. */
export function stepsOf(d: WizardDraft): StepId[] {
  return ['server', 'kind', ...(d.current ? accessSteps(d.current) : []), 'done'];
}

/** The issues each access step owns (the ones a kind does not have never appear). */
const STEP_KEYS: Record<AccessStepId, readonly (keyof AccessIssues)[]> = {
  connection: ['port', 'user', 'keyPath', 'password', 'loginFrom', 'dockerSftp', 'dockerSocket'],
  security: [],
  reach: ['tunnelHost', 'tunnelDbHost'],
  ssh: ['tunnelSftp', 'tunnelPort', 'tunnelUser', 'tunnelKeyPath', 'tunnelPassword'],
  jump: ['jumpHost', 'jumpPort', 'jumpUser', 'jumpKeyPath', 'jumpPassword'],
  database: ['port', 'user', 'password', 'loginFrom'],
  folder: ['folder'],
  test: [],
};

/**
 * The validation of the draft as typed: the server fields and the current access next to the
 * saved ones (an own tunnel login is checked as typed, before it becomes the SFTP access).
 * Secrets already in the keychain count as typed.
 */
export function validate(d: WizardDraft, existing: readonly { id: string; name: string }[], selfId?: string): ServerFormErrors {
  const accesses = d.current ? withAccess(d.saved, d.current) : d.saved;
  const errors = validateServerForm(formOf(d, accesses), existing, 'edit', selfId);
  // The server step only needs a valid host; "add at least one access" is the end's business.
  delete errors.accesses;
  return errors;
}

export type StepIssue = { field: 'name' | 'host'; issue: string } | { field: keyof AccessIssues; issue: string };

/** The issues of one step, in the order of its fields. */
export function stepIssues(step: StepId, d: WizardDraft, errors: ServerFormErrors): StepIssue[] {
  if (step === 'server') {
    const out: StepIssue[] = [];
    if (errors.name) out.push({ field: 'name', issue: errors.name });
    if (errors.host) out.push({ field: 'host', issue: errors.host });
    return out;
  }
  if (step === 'kind' || step === 'done' || !d.current) return [];
  const issues = errors.access[d.current.kind] ?? {};
  return STEP_KEYS[step].flatMap((field) => (issues[field] ? [{ field, issue: issues[field] }] : []));
}

/** The first step with issues before `step` (to send the user back to it). */
export function firstInvalidStep(d: WizardDraft, errors: ServerFormErrors, until: StepId): StepId | null {
  for (const s of stepsOf(d)) {
    if (s === until) return null;
    if (stepIssues(s, d, errors).length > 0) return s;
  }
  return null;
}

/** The fields a change touches, as the issues they own (their errors show from then on, while typing). */
export function touchedBy(prev: AccessForm, patch: Partial<AccessForm>): (keyof AccessIssues)[] {
  const out: (keyof AccessIssues)[] = [];
  const direct: [keyof AccessForm, keyof AccessIssues][] = [
    ['port', 'port'],
    ['user', 'user'],
    ['password', 'password'],
    ['privateKeyPath', 'keyPath'],
    ['folder', 'folder'],
    ['loginFrom', 'loginFrom'],
  ];
  for (const [field, issue] of direct) if (field in patch && patch[field] !== prev[field]) out.push(issue);
  if (patch.docker && patch.docker.socket !== prev.docker.socket) out.push('dockerSocket');
  if (patch.docker && patch.docker.via !== prev.docker.via) out.push('dockerSftp');
  const j = patch.jump;
  if (j) {
    const jump: [keyof typeof j, keyof AccessIssues][] = [
      ['host', 'jumpHost'],
      ['port', 'jumpPort'],
      ['user', 'jumpUser'],
      ['privateKeyPath', 'jumpKeyPath'],
      ['password', 'jumpPassword'],
    ];
    for (const [field, issue] of jump) if (j[field] !== prev.jump[field]) out.push(issue);
  }
  const t = patch.tunnel;
  if (t) {
    const tunnel: [keyof TunnelForm, keyof AccessIssues][] = [
      ['host', 'tunnelHost'],
      ['dbHost', 'tunnelDbHost'],
      ['port', 'tunnelPort'],
      ['user', 'tunnelUser'],
      ['privateKeyPath', 'tunnelKeyPath'],
      ['password', 'tunnelPassword'],
    ];
    for (const [field, issue] of tunnel) if (t[field] !== prev.tunnel[field]) out.push(issue);
  }
  return out;
}

/** Where an access connects, in one line. */
export function accessSummary(a: AccessForm, host: string, thisComputer: string, viaBastion = 'vía bastión'): string {
  const at = (user: string, port?: number) => `${user.trim() ? `${user.trim()}@` : ''}${host}${port ? `:${port}` : ''}`;
  switch (a.kind) {
    case 'local':
      return a.folder.trim() || thisComputer;
    case 'docker':
      return a.docker.via === 'local' ? thisComputer : a.docker.via === 'sftp' ? `SFTP · ${a.docker.socket}` : at(a.user, a.port);
    case 'sftp':
      return a.jump.enabled ? `${at(a.user, a.port)} · ${viaBastion} ${a.jump.host.trim() || '—'}` : at(a.user, a.port);
    default:
      return at(a.user, a.port);
  }
}
