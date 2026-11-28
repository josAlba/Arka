import { describe, expect, it } from 'vitest';
import { bucketIssue, describeCloud, forcesPathStyle, presetEndpoint, PRESETS, S3_PROVIDERS, urlIssue } from './cloud';
import { EMPTY, formIssues, formToDraft, withProvider, withRegion, type Form } from './wizardForm';

const s3Form = (patch: Partial<Form> = {}): Form => ({
  ...EMPTY,
  choice: { kind: 's3' },
  kind: 's3Compatible',
  name: 'R2 · offsite',
  bucket: 'arka-offsite',
  accessKey: 'AKR2',
  secretKey: 'secret',
  ...patch,
});

describe('cloud presets', () => {
  it('derives the endpoint of each provider', () => {
    expect(presetEndpoint('aws', 'eu-west-1')).toBeUndefined();
    expect(presetEndpoint('cloudflareR2', 'auto', 'abc123')).toBe('https://abc123.r2.cloudflarestorage.com');
    expect(presetEndpoint('backblazeB2', 'eu-central-003')).toBe('https://s3.eu-central-003.backblazeb2.com');
    expect(presetEndpoint('wasabi', 'eu-central-2')).toBe('https://s3.eu-central-2.wasabisys.com');
    expect(presetEndpoint('minio', 'us-east-1')).toBeUndefined();
    expect(PRESETS.minio.pathStyle).toBe(true);
    expect(S3_PROVIDERS).toHaveLength(6);
  });

  it('requires TLS except on this computer', () => {
    expect(urlIssue('')).toBe('urlRequired');
    expect(urlIssue('https://cloud.example.com/remote.php/dav/files/jose')).toBeNull();
    expect(urlIssue('http://nas.local/dav')).toBe('urlTls');
    expect(urlIssue('http://127.0.0.1:9000')).toBeNull();
    expect(urlIssue('http://localhost:8080/dav')).toBeNull();
    expect(urlIssue('ftp://x')).toBe('urlInvalid');
    expect(urlIssue('https://user:pw@host')).toBe('urlInvalid');
    expect(urlIssue('https://host/a?x=1')).toBe('urlInvalid');
  });

  it('checks bucket names and path-style', () => {
    expect(bucketIssue('')).toBe('bucketRequired');
    expect(bucketIssue('arka-backups')).toBeNull();
    for (const bad of ['ab', '-abc', 'abc-', 'a..b', '192.168.1.1', 'a b']) expect(bucketIssue(bad)).toBe('bucketInvalid');
    expect(forcesPathStyle('my.bucket')).toBe(true);
    expect(forcesPathStyle('arka-backups')).toBe(false);
  });

  it('describes where a cloud destination keeps its versions', () => {
    expect(describeCloud({ type: 's3', bucket: 'arka', prefix: 'copias/arka' })).toBe('s3://arka/copias/arka');
    expect(describeCloud({ type: 's3', bucket: 'arka', prefix: '' })).toBe('s3://arka');
    expect(describeCloud({ type: 'webDav', url: 'https://c.example.com/dav/', root: 'Arka' })).toBe('https://c.example.com/dav/Arka');
  });
});

describe('the cloud forms of the wizard', () => {
  it('builds an S3 draft from the presets of a provider', () => {
    let f = withProvider(s3Form(), 'cloudflareR2');
    expect(formIssues(f)).toContain('accountRequired');
    f = withRegion(f, { account: 'acc123' });
    expect(f.endpoint).toBe('https://acc123.r2.cloudflarestorage.com');
    expect(formIssues(f)).toEqual([]);
    expect(formToDraft(f)).toEqual({
      kind: 's3Compatible',
      location: {
        type: 's3',
        provider: 'cloudflareR2',
        endpoint: 'https://acc123.r2.cloudflarestorage.com',
        region: 'auto',
        bucket: 'arka-offsite',
        prefix: 'arka',
        pathStyle: false,
        accessKey: 'AKR2',
        secretKey: 'secret',
      },
    });
  });

  it('sends no endpoint for Amazon S3 and path-style for MinIO', () => {
    const aws = formToDraft(withProvider(s3Form(), 'aws'));
    expect(aws?.location.type === 's3' ? aws.location.endpoint : 'not s3').toBeUndefined();
    const minio = withProvider(s3Form({ endpoint: '' }), 'minio');
    expect(formIssues(minio)).toContain('urlRequired');
    const ready = { ...minio, endpoint: 'http://127.0.0.1:9000' };
    expect(formIssues(ready)).toEqual([]);
    const draft = formToDraft(ready);
    expect(draft?.location.type === 's3' && draft.location.pathStyle).toBe(true);
    expect(formIssues(s3Form({ secretKey: '', bucket: 'A..b' }))).toEqual(expect.arrayContaining(['secretRequired', 'bucketInvalid']));
  });

  it('builds a WebDAV draft', () => {
    const f: Form = { ...EMPTY, choice: { kind: 'webDav' }, kind: 'webDav', name: 'Nextcloud', url: 'http://cloud.example.com/dav', user: 'jose', password: 'app' };
    expect(formIssues(f)).toEqual(['urlTls']);
    const ok = { ...f, url: 'https://cloud.example.com/remote.php/dav/files/jose', davRoot: '/Arka/' };
    expect(formIssues(ok)).toEqual([]);
    expect(formToDraft(ok)).toEqual({
      kind: 'webDav',
      location: { type: 'webDav', url: 'https://cloud.example.com/remote.php/dav/files/jose', root: 'Arka', user: 'jose', password: 'app' },
    });
  });
});
