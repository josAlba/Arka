/**
 * Cloud destinations (SDD §14.4 "Ubicación y acceso", RF-36): the presets of each S3
 * provider (endpoint, region, addressing) and the checks the wizard shows before "Probar".
 * The backend validates the same rules (HttpsUrl, BucketName, S3Region): this only gives the
 * user an early answer.
 */
import type { S3ProviderDto } from '@/lib/contracts-destinations';

export const S3_PROVIDERS: readonly S3ProviderDto[] = ['aws', 'cloudflareR2', 'backblazeB2', 'wasabi', 'minio', 'other'];

/** The display name of a provider (a proper noun: not translated). */
export const PROVIDER_NAMES: Record<S3ProviderDto, string> = {
  aws: 'Amazon S3',
  cloudflareR2: 'Cloudflare R2',
  backblazeB2: 'Backblaze B2',
  wasabi: 'Wasabi',
  minio: 'MinIO',
  other: 'S3',
};

export interface ProviderPreset {
  /** The region a new destination starts with. */
  region: string;
  /** Suggested regions (Amazon S3, B2, Wasabi); empty: free text. */
  regions: readonly string[];
  /** The endpoint is derived (`account` only for R2); `undefined`: typed by the user. */
  endpoint?: (region: string, account: string) => string;
  /** The provider needs the account id of its endpoint (R2). */
  needsAccount: boolean;
  /** `https://endpoint/bucket/key` by default (MinIO). */
  pathStyle: boolean;
}

export const PRESETS: Record<S3ProviderDto, ProviderPreset> = {
  aws: {
    region: 'eu-west-1',
    regions: ['eu-west-1', 'eu-west-2', 'eu-west-3', 'eu-central-1', 'eu-south-2', 'eu-north-1', 'us-east-1', 'us-east-2', 'us-west-2', 'ca-central-1', 'sa-east-1', 'ap-southeast-1', 'ap-northeast-1'],
    needsAccount: false,
    pathStyle: false,
  },
  cloudflareR2: {
    region: 'auto',
    regions: [],
    endpoint: (_region, account) => `https://${account.trim() || '<ACCOUNT_ID>'}.r2.cloudflarestorage.com`,
    needsAccount: true,
    pathStyle: false,
  },
  backblazeB2: {
    region: 'eu-central-003',
    regions: ['eu-central-003', 'us-west-001', 'us-west-002', 'us-west-004', 'us-east-005'],
    endpoint: (region) => `https://s3.${region.trim()}.backblazeb2.com`,
    needsAccount: false,
    pathStyle: false,
  },
  wasabi: {
    region: 'eu-central-1',
    regions: ['eu-central-1', 'eu-central-2', 'eu-west-1', 'eu-west-2', 'us-east-1', 'us-east-2', 'us-west-1', 'ap-northeast-1'],
    endpoint: (region) => `https://s3.${region.trim()}.wasabisys.com`,
    needsAccount: false,
    pathStyle: false,
  },
  minio: { region: 'us-east-1', regions: [], needsAccount: false, pathStyle: true },
  other: { region: 'us-east-1', regions: [], needsAccount: false, pathStyle: false },
};

/** The endpoint of a provider for a region and an account (`undefined`: Amazon S3 or typed). */
export function presetEndpoint(provider: S3ProviderDto, region: string, account = ''): string | undefined {
  return PRESETS[provider].endpoint?.(region, account);
}

const LOOPBACK = /^(localhost|127\.\d{1,3}\.\d{1,3}\.\d{1,3}|\[::1\])(:\d+)?$/i;

/** `https://…`, or `http://` only to this computer (SDD §16: TLS required). */
export function urlIssue(raw: string): 'urlRequired' | 'urlTls' | 'urlInvalid' | null {
  const value = raw.trim();
  if (!value) return 'urlRequired';
  const match = /^(https?):\/\/([^/?#@\s]+)(\/[^?#\s]*)?$/i.exec(value);
  if (!match) return 'urlInvalid';
  const [, scheme = '', authority = ''] = match;
  if (value.includes('..')) return 'urlInvalid';
  if (scheme.toLowerCase() === 'http' && !LOOPBACK.test(authority)) return 'urlTls';
  return null;
}

/** S3 bucket names: 3–63 letters, digits, `.`, `-` and `_`, alphanumeric at both ends. */
export function bucketIssue(raw: string): 'bucketRequired' | 'bucketInvalid' | null {
  const value = raw.trim();
  if (!value) return 'bucketRequired';
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._-]{1,61}[a-zA-Z0-9]$/.test(value) || value.includes('..') || /^\d+\.\d+\.\d+\.\d+$/.test(value)) return 'bucketInvalid';
  return null;
}

/** A bucket with dots or capitals only works path-style (the wildcard certificate). */
export function forcesPathStyle(bucket: string): boolean {
  return /[.A-Z_]/.test(bucket.trim());
}

/** `s3://bucket/prefix` or `https://host/dav/root`: where it is, in one line. */
export function describeCloud(l: { type: 's3'; bucket: string; prefix: string } | { type: 'webDav'; url: string; root: string }): string {
  if (l.type === 's3') return l.prefix.trim() ? `s3://${l.bucket.trim()}/${l.prefix.trim().replace(/^\/+/, '')}` : `s3://${l.bucket.trim()}`;
  const url = l.url.trim().replace(/\/+$/, '');
  return l.root.trim() ? `${url}/${l.root.trim().replace(/^\/+/, '')}` : url;
}

/**
 * The provider of an S3 destination by its name, shown instead of the kind next to the icon
 * (the cloud icon carries no logo). `undefined`: show the kind.
 */
export function providerName(d: { kind: string; location: { provider?: S3ProviderDto } }): string | undefined {
  const provider = d.location.provider;
  return d.kind === 's3Compatible' && provider && provider !== 'other' ? PROVIDER_NAMES[provider] : undefined;
}
