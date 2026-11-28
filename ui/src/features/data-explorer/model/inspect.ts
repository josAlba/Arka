/** What the inspector of a cell shows: the whole value read back, or the cell received. */
import type { ExplorerCellDto, ExplorerCellValueDto } from '@/lib/contracts-explorer';
import { fromBase64, fromHex } from './cells';

/** What the inspector shows, from the whole value or from the cell received. */
export interface InspectedValue {
  kind: string;
  text?: string;
  bytes?: Uint8Array;
  size: number;
  mime?: string;
  /** Only the beginning of the value. */
  partial: boolean;
}

export function inspectValue(cell: ExplorerCellDto | undefined, full: ExplorerCellValueDto | undefined): InspectedValue {
  if (full) {
    if (full.kind === 'blob') return { kind: 'blob', bytes: full.base64 ? fromBase64(full.base64) : new Uint8Array(), size: full.size, ...(full.mime ? { mime: full.mime } : {}), partial: full.truncated };
    return { kind: full.kind, ...(full.text !== undefined ? { text: full.text } : {}), size: full.size, partial: full.truncated };
  }
  if (!cell || cell.kind === 'null') return { kind: 'null', size: 0, partial: false };
  if (cell.kind === 'blob') return { kind: 'blob', bytes: fromHex(cell.head), size: cell.size, ...(cell.mime ? { mime: cell.mime } : {}), partial: cell.size > cell.head.length / 2 };
  if (cell.kind === 'text') return { kind: 'text', text: cell.value, size: cell.value.length, partial: cell.fullLength !== undefined };
  return { kind: cell.kind, text: cell.value, size: cell.value.length, partial: false };
}

