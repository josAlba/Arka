/** The form of the destination wizard (SDD §14.4) and the draft it sends to the backend. */
import type { DestinationDraft, DestinationKindDto } from '@/lib/contracts-destinations';

export type Security = 'plain' | 'explicitTls' | 'implicitTls';
export type Choice = { kind: 'volume'; uuid: string } | { kind: 'sftp' } | { kind: 'ftp' } | null;

export interface Form {
  choice: Choice;
  kind: DestinationKindDto;
  name: string;
  root: string;
  host: string;
  port: number;
  user: string;
  password: string;
  remoteRoot: string;
  security: Security;
  /** The host key the user confirmed after a test (TOFU); sent with the draft. */
  hostKey: string | null;
}

export const EMPTY: Form = { choice: null, kind: 'usbStick', name: '', root: 'Arka', host: '', port: 22, user: '', password: '', remoteRoot: '/backups/arka', security: 'explicitTls', hostKey: null };

/** The draft the backend tests, browses and adds. */
export function formToDraft(f: Form): DestinationDraft | null {
  if (!f.choice) return null;
  if (f.choice.kind === 'volume') return { kind: f.kind, location: { type: 'volume', volumeUuid: f.choice.uuid, root: f.root.trim() } };
  const access =
    f.choice.kind === 'sftp'
      ? { kind: 'sftp' as const, port: f.port, user: f.user.trim(), password: f.password }
      : { kind: 'ftp' as const, port: f.port, user: f.user.trim(), password: f.password, security: f.security };
  return {
    kind: f.choice.kind,
    location: { type: 'remote', host: f.host.trim(), access, root: f.remoteRoot.trim(), ...(f.hostKey ? { hostKey: f.hostKey } : {}) },
  };
}

/** Problems of the location step (i18n keys of `wizard.issues`). */
export function formIssues(f: Form): ('nameRequired' | 'volumeRequired' | 'hostRequired' | 'userRequired' | 'rootAbsolute')[] {
  const out: ReturnType<typeof formIssues> = [];
  if (!f.choice) out.push('volumeRequired');
  if (!f.name.trim()) out.push('nameRequired');
  if (f.choice && f.choice.kind !== 'volume') {
    if (!f.host.trim()) out.push('hostRequired');
    if (!f.user.trim()) out.push('userRequired');
    if (!f.remoteRoot.trim().startsWith('/')) out.push('rootAbsolute');
  }
  return out;
}

