/**
 * The inspector of a cell (SDD §14.13): the whole value read from the temporary database —
 * JSON formatted, long text wrapped with its length, a BLOB as an image (when it is one) and
 * in hexadecimal — with its original and SQLite types and a copy button.
 */
import { Check, Copy, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton, Segmented, Skeleton } from '@/design-system/primitives';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { ExplorerCellDto, ExplorerColumnDto, ExplorerRowDto } from '@/lib/contracts-explorer';
import { formatBytes, formatNumber } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useExplorerCell } from '@/lib/ipc-explorer';
import { hexDump, prettyJson } from '../model/cells';
import { inspectValue, type InspectedValue } from '../model/inspect';
import { KindIcon } from './Grid';

export interface InspectedColumn {
  name: string;
  kind?: ExplorerColumnDto['kind'];
  originalType?: string;
  sqliteType?: string;
}

export function CellInspector({
  explorerId,
  table,
  column,
  row,
  rowNumber,
  cell,
  onClose,
}: {
  explorerId: string;
  /** Absent for results of a query (no rowid to read the whole cell). */
  table?: string;
  column: InspectedColumn;
  row: ExplorerRowDto | undefined;
  rowNumber: number;
  cell: ExplorerCellDto | undefined;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const req = table && row?.rowid ? { explorerId, table, rowid: row.rowid, column: column.name } : null;
  const full = useExplorerCell(req);
  const value = inspectValue(cell, full.data);
  const [copied, setCopied] = useState(false);
  const json = useMemo(() => (value.text !== undefined ? prettyJson(value.text) : null), [value.text]);
  const copy = () => {
    const text = value.kind === 'blob' && value.bytes ? [...value.bytes].map((b) => b.toString(16).padStart(2, '0')).join('') : (json ?? value.text ?? '');
    void navigator.clipboard?.writeText(text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1_500);
    });
  };

  return (
    <motion.aside
      data-explorer-inspector
      aria-label={t('explorer.inspector.title')}
      initial={{ opacity: 0, x: reduced ? 0 : 12 }}
      animate={{ opacity: 1, x: 0 }}
      transition={reduced ? reducedPreset : quick}
      className="flex w-[380px] shrink-0 flex-col border-l border-border-1 bg-bg-1"
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          onClose();
        }
      }}
      data-testid="cell-inspector"
    >
      <header className="flex items-start gap-2 border-b border-border-1 px-4 py-3">
        <span className="mt-0.5 grid size-7 shrink-0 place-items-center rounded-sm bg-hover text-fg-2">
          <KindIcon kind={column.kind} size={13} />
        </span>
        <div className="min-w-0 flex-1">
          <h4 className="num truncate text-sm font-semibold text-fg-1">{column.name}</h4>
          <p className="num truncate text-[11px] text-fg-3">
            {t('explorer.inspector.row', { row: formatNumber(rowNumber, locale) })}
            {column.originalType && ` · ${column.originalType}`}
            {column.sqliteType !== undefined && ` → ${column.sqliteType || t('explorer.structure.noAffinity')}`}
          </p>
        </div>
        <IconButton size="sm" label={copied ? t('explorer.inspector.copied') : t('explorer.inspector.copy')} icon={copied ? <Check size={14} className="text-ok" /> : <Copy size={14} />} onClick={copy} disabled={value.kind === 'null'} />
        <IconButton size="sm" label={t('explorer.inspector.close')} icon={<X size={14} />} onClick={onClose} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto p-4">
        {req && full.isLoading ? (
          <div className="flex flex-col gap-2" aria-busy aria-label={t('explorer.inspector.loading')}>
            <Skeleton className="h-4 w-3/4" />
            <Skeleton className="h-24 w-full" />
          </div>
        ) : (
          <Value key={`${rowNumber}:${column.name}:${full.dataUpdatedAt}`} value={value} json={json} />
        )}
        {!table && <p className="mt-3 text-[11px] text-fg-3">{t('explorer.inspector.notInTable')}</p>}
      </div>
    </motion.aside>
  );
}

function Value({ value, json }: { value: InspectedValue; json: string | null }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const [blobView, setBlobView] = useState<'image' | 'hex'>(value.mime ? 'image' : 'hex');
  const imageUrl = useMemo(() => {
    if (!value.mime || !value.bytes || value.partial) return null;
    let bin = '';
    for (const b of value.bytes) bin += String.fromCharCode(b);
    return `data:${value.mime};base64,${btoa(bin)}`;
  }, [value.bytes, value.mime, value.partial]);

  if (value.kind === 'null') return <p className="rounded-md bg-hover px-3 py-2.5 text-sm text-fg-2">{t('explorer.inspector.null')}</p>;
  if (value.kind === 'blob') {
    const lines = hexDump(value.bytes ?? new Uint8Array());
    return (
      <div className="flex flex-col gap-3">
        <div className="flex items-center justify-between">
          <span className="num text-xs text-fg-2">
            {value.mime ? `${value.mime} · ` : ''}
            {formatBytes(value.size, locale)}
          </span>
          {imageUrl && (
            <Segmented
              size="sm"
              label={t('explorer.inspector.image')}
              value={blobView}
              onChange={setBlobView}
              options={[
                { value: 'image', label: t('explorer.inspector.image') },
                { value: 'hex', label: t('explorer.inspector.hex') },
              ]}
            />
          )}
        </div>
        {imageUrl && blobView === 'image' ? (
          <div className="grid place-items-center rounded-md border border-border-1 bg-[repeating-conic-gradient(var(--surface-hover)_0_25%,transparent_0_50%)] bg-[length:16px_16px] p-4">
            <img src={imageUrl} alt={t('explorer.inspector.image')} className="max-h-72 max-w-full [image-rendering:pixelated]" style={{ minWidth: 128 }} data-testid="inspector-image" />
          </div>
        ) : (
          <pre className="num overflow-x-auto rounded-md border border-border-1 bg-bg-0/60 p-3 text-[11px] leading-5 text-fg-2" data-testid="inspector-hex">
            {lines.map((l) => (
              <div key={l.offset} className="flex gap-3 whitespace-pre">
                <span className="text-fg-3">{l.offset}</span>
                <span className="text-fg-1">{l.hex.padEnd(47, ' ')}</span>
                <span className="text-fg-3">{l.ascii}</span>
              </div>
            ))}
          </pre>
        )}
        {(value.partial || value.size > 512) && <p className="text-[11px] text-fg-3">{t('explorer.inspector.truncatedHex', { size: formatBytes(Math.min(value.size, 512), locale) })}</p>}
      </div>
    );
  }
  const text = value.text ?? '';
  return (
    <div className="flex flex-col gap-2">
      <span className="num text-xs text-fg-2">
        {json ? `${t('explorer.inspector.json')} · ` : value.kind === 'text' ? `${t('explorer.inspector.text')} · ` : ''}
        {t('explorer.inspector.chars', { count: [...text].length })}
      </span>
      {json ? <JsonView text={json} /> : <pre className="num rounded-md border border-border-1 bg-bg-0/60 p-3 text-[12px] leading-relaxed break-words whitespace-pre-wrap text-fg-1" data-testid="inspector-text">{text}</pre>}
      {value.partial && <p className="text-[11px] text-fg-3">{t('explorer.inspector.truncatedPreview')}</p>}
    </div>
  );
}

/** Formatted JSON with keys, strings and numbers told apart (colour + position, never alone). */
function JsonView({ text }: { text: string }) {
  const parts = useMemo(() => text.split(/("(?:\\.|[^"\\])*"(?=\s*:)|"(?:\\.|[^"\\])*"|-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?|true|false|null)/g), [text]);
  return (
    <pre className="num rounded-md border border-border-1 bg-bg-0/60 p-3 text-[12px] leading-relaxed break-words whitespace-pre-wrap text-fg-2" data-testid="inspector-json">
      {parts.map((p, i) => {
        if (i % 2 === 0) return p;
        const next = parts[i + 1] ?? '';
        const cls = p.startsWith('"') ? (/^\s*:/.test(next) ? 'text-info' : 'text-ok') : p === 'null' ? 'text-fg-3' : 'text-warn';
        return (
          <span key={i} className={cls}>
            {p}
          </span>
        );
      })}
    </pre>
  );
}
