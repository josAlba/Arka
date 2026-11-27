/** SSH host key fingerprints, made readable: "SHA256:" + groups of 4 characters. */
export interface ChunkedFingerprint {
  hash: string;
  groups: string[];
}

export function chunkFingerprint(fingerprint: string, size = 4): ChunkedFingerprint {
  const i = fingerprint.indexOf(':');
  const hash = i > 0 ? fingerprint.slice(0, i) : '';
  const body = i > 0 ? fingerprint.slice(i + 1) : fingerprint;
  const groups: string[] = [];
  for (let k = 0; k < body.length; k += size) groups.push(body.slice(k, k + size));
  return { hash, groups };
}

/** "SHA256:9f2c…e41a" for compact places. */
export function shortFingerprint(fingerprint: string): string {
  const { hash, groups } = chunkFingerprint(fingerprint);
  if (groups.length <= 2) return fingerprint;
  return `${hash ? `${hash}:` : ''}${groups[0]}…${groups.at(-1)}`;
}
