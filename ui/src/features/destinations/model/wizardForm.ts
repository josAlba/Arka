/** The form of the destination wizard (SDD §14.4) and the draft it sends to the backend. */
import type { DestinationDraft, DestinationKindDto, S3ProviderDto } from '@/lib/contracts-destinations';
import { bucketIssue, forcesPathStyle, PRESETS, presetEndpoint, urlIssue } from './cloud';

export type Security = 'plain' | 'explicitTls' | 'implicitTls';
export type Choice = { kind: 'volume'; uuid: string } | { kind: 'sftp' } | { kind: 'ftp' } | { kind: 's3' } | { kind: 'webDav' } | null;

export interface Form {
  choice: Choice;
  kind: DestinationKindDto;
  name: string;
  root: string;
  host: string;
  port: number;
  user: string;
  /** How SFTP logs in (`AccessParts.SshAuthFields`), as a server access does. */
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  remoteRoot: string;
  security: Security;
  /** The host key the user confirmed after a test (TOFU); sent with the draft. */
  hostKey: string | null;
  // --- S3 ---------------------------------------------------------------------
  provider: S3ProviderDto;
  /** The account id of a Cloudflare R2 endpoint. */
  account: string;
  region: string;
  /** Typed (MinIO, other) or derived from the preset; empty for Amazon S3. */
  endpoint: string;
  bucket: string;
  prefix: string;
  pathStyle: boolean;
  accessKey: string;
  secretKey: string;
  // --- WebDAV -----------------------------------------------------------------
  url: string;
  davRoot: string;
}

export const EMPTY: Form = {
  choice: null,
  kind: 'usbStick',
  name: '',
  root: 'Arka',
  host: '',
  port: 22,
  user: '',
  auth: 'password',
  password: '',
  privateKeyPath: '~/.ssh/id_ed25519',
  passphrase: '',
  remoteRoot: '/backups/arka',
  security: 'explicitTls',
  hostKey: null,
  provider: 'aws',
  account: '',
  region: PRESETS.aws.region,
  endpoint: '',
  bucket: '',
  prefix: 'arka',
  pathStyle: false,
  accessKey: '',
  secretKey: '',
  url: '',
  davRoot: 'Arka',
};

/** The form after choosing a provider: its region, endpoint and addressing. */
export function withProvider(f: Form, provider: S3ProviderDto): Form {
  const preset = PRESETS[provider];
  return { ...f, provider, region: preset.region, pathStyle: preset.pathStyle, endpoint: presetEndpoint(provider, preset.region, f.account) ?? '' };
}

/** The form after typing a region or an account: a derived endpoint follows them. */
export function withRegion(f: Form, patch: { region?: string; account?: string }): Form {
  const next = { ...f, ...patch };
  const derived = presetEndpoint(next.provider, next.region, next.account);
  return derived !== undefined ? { ...next, endpoint: derived } : next;
}

/** The draft the backend tests, browses and adds. */
export function formToDraft(f: Form): DestinationDraft | null {
  if (!f.choice) return null;
  if (f.choice.kind === 'volume') return { kind: f.kind, location: { type: 'volume', volumeUuid: f.choice.uuid, root: f.root.trim() } };
  if (f.choice.kind === 's3') {
    return {
      kind: 's3Compatible',
      location: {
        type: 's3',
        provider: f.provider,
        ...(f.provider !== 'aws' && f.endpoint.trim() ? { endpoint: f.endpoint.trim() } : {}),
        region: f.region.trim(),
        bucket: f.bucket.trim(),
        prefix: f.prefix.trim().replace(/^\/+|\/+$/g, ''),
        pathStyle: f.pathStyle || forcesPathStyle(f.bucket),
        accessKey: f.accessKey.trim(),
        ...(f.secretKey ? { secretKey: f.secretKey } : {}),
      },
    };
  }
  if (f.choice.kind === 'webDav') {
    return {
      kind: 'webDav',
      location: { type: 'webDav', url: f.url.trim(), root: f.davRoot.trim().replace(/^\/+|\/+$/g, ''), user: f.user.trim(), ...(f.password ? { password: f.password } : {}) },
    };
  }
  const access =
    f.choice.kind === 'sftp'
      ? {
          kind: 'sftp' as const,
          port: f.port,
          user: f.user.trim(),
          auth:
            f.auth === 'password'
              ? { method: 'password' as const, ...(f.password ? { password: f.password } : {}) }
              : {
                  method: 'privateKey' as const,
                  keyPath: f.privateKeyPath.trim(),
                  ...(f.passphrase ? { passphrase: f.passphrase } : {}),
                },
        }
      : { kind: 'ftp' as const, port: f.port, user: f.user.trim(), password: f.password, security: f.security };
  return {
    kind: f.choice.kind,
    location: { type: 'remote', host: f.host.trim(), access, root: f.remoteRoot.trim(), ...(f.hostKey ? { hostKey: f.hostKey } : {}) },
  };
}

export type FormIssue =
  | 'nameRequired'
  | 'volumeRequired'
  | 'hostRequired'
  | 'userRequired'
  | 'passwordRequired'
  | 'keyPathRequired'
  | 'rootAbsolute'
  | 'urlRequired'
  | 'urlTls'
  | 'urlInvalid'
  | 'bucketRequired'
  | 'bucketInvalid'
  | 'regionRequired'
  | 'accountRequired'
  | 'accessKeyRequired'
  | 'secretRequired';

/** Problems of the location step (i18n keys of `wizard.issues`). */
export function formIssues(f: Form): FormIssue[] {
  const out: FormIssue[] = [];
  if (!f.choice) out.push('volumeRequired');
  if (!f.name.trim()) out.push('nameRequired');
  if (f.choice?.kind === 's3') {
    if (PRESETS[f.provider].needsAccount && !f.account.trim()) out.push('accountRequired');
    if (f.provider !== 'aws') {
      const url = urlIssue(f.endpoint);
      if (url) out.push(url);
    }
    if (!/^[a-z0-9-]{1,32}$/i.test(f.region.trim())) out.push('regionRequired');
    const bucket = bucketIssue(f.bucket);
    if (bucket) out.push(bucket);
    if (!f.accessKey.trim()) out.push('accessKeyRequired');
    if (!f.secretKey) out.push('secretRequired');
  } else if (f.choice?.kind === 'webDav') {
    const url = urlIssue(f.url);
    if (url) out.push(url);
    if (!f.user.trim()) out.push('userRequired');
    if (!f.password) out.push('secretRequired');
  } else if (f.choice && f.choice.kind !== 'volume') {
    if (!f.host.trim()) out.push('hostRequired');
    if (!f.user.trim()) out.push('userRequired');
    if (f.choice.kind === 'sftp' && f.auth === 'key') {
      if (!f.privateKeyPath.trim()) out.push('keyPathRequired');
    } else if (!f.password) {
      out.push('passwordRequired');
    }
    if (!f.remoteRoot.trim().startsWith('/')) out.push('rootAbsolute');
  }
  return out;
}
