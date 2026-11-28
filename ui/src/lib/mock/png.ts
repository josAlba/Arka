/**
 * A tiny PNG encoder (RGBA, stored deflate blocks) so the mock can ship an example uploaded
 * image without a binary asset, plus the signature checks of an upload (the mock mirrors the
 * backend: PNG, JPEG, WebP or GIF up to 5 MB, never SVG).
 */
import type { UploadFormat } from '../images';

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (const b of bytes) c = (CRC_TABLE[(c ^ b) & 0xff] ?? 0) ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function adler32(bytes: Uint8Array): number {
  let a = 1;
  let b = 0;
  for (const x of bytes) {
    a = (a + x) % 65521;
    b = (b + a) % 65521;
  }
  return ((b << 16) | a) >>> 0;
}

function u32(n: number): number[] {
  return [(n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff];
}

function chunk(type: string, data: Uint8Array): number[] {
  const typed = new Uint8Array(4 + data.length);
  for (let i = 0; i < 4; i++) typed[i] = type.charCodeAt(i);
  typed.set(data, 4);
  return [...u32(data.length), ...Array.from(typed), ...u32(crc32(typed))];
}

/** zlib stream of `raw` with stored (uncompressed) deflate blocks. */
function zlibStored(raw: Uint8Array): Uint8Array {
  const out: number[] = [0x78, 0x01];
  const blocks = Math.max(1, Math.ceil(raw.length / 65535));
  for (let k = 0; k < blocks; k++) {
    const block = raw.subarray(k * 65535, (k + 1) * 65535);
    const n = block.length;
    out.push(k === blocks - 1 ? 1 : 0, n & 0xff, n >>> 8, ~n & 0xff, (~n >>> 8) & 0xff);
    for (const byte of block) out.push(byte);
  }
  out.push(...u32(adler32(raw)));
  return Uint8Array.from(out);
}

/** Encodes `width × height` RGBA pixels (row-major) as a PNG. */
export function encodePng(width: number, height: number, rgba: Uint8Array): Uint8Array {
  const raw = new Uint8Array(height * (width * 4 + 1));
  for (let y = 0; y < height; y++) {
    raw[y * (width * 4 + 1)] = 0; // filter: none
    raw.set(rgba.subarray(y * width * 4, (y + 1) * width * 4), y * (width * 4 + 1) + 1);
  }
  const ihdr = Uint8Array.from([...u32(width), ...u32(height), 8, 6, 0, 0, 0]);
  const parts = [[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a], chunk('IHDR', ihdr), chunk('IDAT', zlibStored(raw)), chunk('IEND', new Uint8Array(0))];
  return Uint8Array.from(parts.flat());
}

/**
 * The example logo of the mock ("nas-media"): a warm gradient disc with a white play
 * triangle, 48 × 48.
 */
export function exampleLogoPng(size = 48): Uint8Array {
  const px = new Uint8Array(size * size * 4);
  const c = (size - 1) / 2;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      const i = (y * size + x) * 4;
      const t = (x + y) / (2 * (size - 1));
      // Gradient from coral (#ff7a59) to violet (#7c5cff).
      let r = Math.round(255 + (124 - 255) * t);
      let g = Math.round(122 + (92 - 122) * t);
      let b = Math.round(89 + (255 - 89) * t);
      // White play triangle in the middle.
      const u = (x - c) / size;
      const v = (y - c) / size;
      if (u > -0.16 && u < 0.24 && Math.abs(v) < (0.24 - u) * 0.72) {
        r = 255;
        g = 255;
        b = 255;
      }
      px[i] = r;
      px[i + 1] = g;
      px[i + 2] = b;
      px[i + 3] = 255;
    }
  }
  return encodePng(size, size, px);
}

export { MAX_UPLOAD_BYTES, sniffImage } from '../images';

const MIME: Record<UploadFormat, string> = { png: 'image/png', jpeg: 'image/jpeg', webp: 'image/webp', gif: 'image/gif' };

/** `data:` URL of image bytes. */
export function dataUrl(bytes: Uint8Array, format: UploadFormat): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return `data:${MIME[format]};base64,${btoa(binary)}`;
}
