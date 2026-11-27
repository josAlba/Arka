/** How the sheet and the inspector show a value. */
import type { ColumnKind, ExplorerCellDto } from '@/lib/contracts-explorer';

/** Zero dates of MySQL (`0000-00-00`), kept as text by the conversion. */
export function isZeroDate(text: string): boolean {
  return /^0000-00-00/.test(text);
}

/** The text of a cell for the sheet (one line). */
export function cellText(cell: ExplorerCellDto): string {
  switch (cell.kind) {
    case 'null':
      return 'NULL';
    case 'integer':
    case 'real':
      return cell.value;
    case 'text':
      return cell.value.replace(/\s*\n\s*/g, ' ⏎ ');
    case 'blob':
      return `0x${cell.head}`;
  }
}

/** Right-aligned (numbers). */
export function alignsRight(kind: ColumnKind | undefined, cell?: ExplorerCellDto): boolean {
  if (kind === 'integer' || kind === 'real' || kind === 'decimal' || kind === 'bit') return true;
  return kind === undefined && (cell?.kind === 'integer' || cell?.kind === 'real');
}

/** Pretty JSON, or `null` if the text is not JSON. */
export function prettyJson(text: string): string | null {
  const trimmed = text.trim();
  if (!(trimmed.startsWith('{') || trimmed.startsWith('['))) return null;
  try {
    return JSON.stringify(JSON.parse(trimmed), null, 2);
  } catch {
    return null;
  }
}

/** Bytes of a base64 string. */
export function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function fromHex(hex: string): Uint8Array {
  const out = new Uint8Array(Math.floor(hex.length / 2));
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

/** A classic hex dump: offset, 16 bytes and their printable characters. */
export function hexDump(bytes: Uint8Array, max = 512): { offset: string; hex: string; ascii: string }[] {
  const lines: { offset: string; hex: string; ascii: string }[] = [];
  const n = Math.min(bytes.length, max);
  for (let o = 0; o < n; o += 16) {
    const slice = bytes.slice(o, Math.min(o + 16, n));
    lines.push({
      offset: o.toString(16).padStart(8, '0'),
      hex: [...slice].map((b) => b.toString(16).padStart(2, '0')).join(' '),
      ascii: [...slice].map((b) => (b >= 0x20 && b < 0x7f ? String.fromCharCode(b) : '·')).join(''),
    });
  }
  return lines;
}

/** Default width of a column by its kind (px). */
export function columnWidth(kind: ColumnKind | undefined, name: string): number {
  const base =
    kind === 'integer' || kind === 'bit' || kind === 'boolean'
      ? 96
      : kind === 'real' || kind === 'decimal'
        ? 128
        : kind === 'date' || kind === 'time'
          ? 120
          : kind === 'dateTime'
            ? 176
            : kind === 'json'
              ? 260
              : kind === 'binary'
                ? 150
                : 200;
  return Math.max(base, Math.min(260, name.length * 8 + 48));
}
