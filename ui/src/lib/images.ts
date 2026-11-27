/**
 * Upload rules of an icon image, mirrored from the backend (SDD §6.10.1): PNG, JPEG, WebP or
 * GIF of 5 MB at most, recognised by their signature; SVG never (it can carry scripts). The
 * backend checks again and normalises to a 256 × 256 PNG: this only spares a round trip.
 */
export type UploadFormat = 'png' | 'jpeg' | 'webp' | 'gif';

export const MAX_UPLOAD_BYTES = 5 * 1024 * 1024;

/** The format of an upload by its signature; `svg` and `unknown` are refused. */
export function sniffImage(bytes: Uint8Array): UploadFormat | 'svg' | 'unknown' {
  const starts = (sig: readonly number[]) => sig.every((b, i) => bytes[i] === b);
  if (starts([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return 'png';
  if (starts([0xff, 0xd8, 0xff])) return 'jpeg';
  if (starts([0x52, 0x49, 0x46, 0x46]) && bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50) return 'webp';
  if (starts([0x47, 0x49, 0x46, 0x38])) return 'gif';
  const head = new TextDecoder().decode(bytes.subarray(0, 1024)).trimStart().toLowerCase();
  if (head.startsWith('<?xml') || head.includes('<svg')) return 'svg';
  return 'unknown';
}

export type UploadProblem = { kind: 'svg' } | { kind: 'type' } | { kind: 'size'; bytes: number };

/** Why a file cannot be uploaded (`null` = it can). */
export function checkUpload(bytes: Uint8Array): UploadProblem | null {
  const format = sniffImage(bytes);
  if (format === 'svg') return { kind: 'svg' };
  if (format === 'unknown') return { kind: 'type' };
  if (bytes.length > MAX_UPLOAD_BYTES) return { kind: 'size', bytes: bytes.length };
  return null;
}
