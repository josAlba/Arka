/**
 * The frame of every chart: a title, the chart as an image with a summary for screen readers,
 * and a toggle to see the same data as a table (SDD §14.7: never colour or shape alone).
 */
import { Table2, LineChart } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';

export function ChartFrame({
  title,
  summary,
  chart,
  table,
  legend,
  testId,
}: {
  title: string;
  /** What the chart says, in one sentence (`aria-label` of the image). */
  summary: string;
  chart: ReactNode;
  table: ReactNode;
  legend?: ReactNode;
  testId?: string;
}) {
  const { t } = useTranslation('charts');
  const { reduced } = useMotionPreference();
  const [asTable, setAsTable] = useState(false);
  return (
    <figure className="m-0 flex flex-col gap-2" data-testid={testId}>
      <figcaption className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-fg-2">{title}</span>
        <button
          type="button"
          className="inline-flex items-center gap-1 rounded-[4px] px-1.5 py-0.5 text-[11px] text-fg-3 hover:bg-hover hover:text-fg-1 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent"
          aria-pressed={asTable}
          onClick={() => setAsTable((v) => !v)}
        >
          {asTable ? <LineChart size={12} aria-hidden /> : <Table2 size={12} aria-hidden />}
          {asTable ? t('table.hide') : t('table.show')}
        </button>
      </figcaption>
      <AnimatePresence mode="wait" initial={false}>
        <motion.div
          key={asTable ? 'table' : 'chart'}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={reduced ? reducedPreset : quick}
        >
          {asTable ? (
            <div className="max-h-56 overflow-auto rounded-sm border border-border-1">{table}</div>
          ) : (
            <div role="img" aria-label={summary}>
              {chart}
            </div>
          )}
        </motion.div>
      </AnimatePresence>
      {!asTable && legend}
    </figure>
  );
}

/** A compact data table (the fallback of a chart). */
export function DataTable({ head, rows }: { head: string[]; rows: ReactNode[][] }) {
  return (
    <table className="w-full border-collapse text-[11px]">
      <thead className="sticky top-0 bg-bg-2 text-fg-3">
        <tr>
          {head.map((h) => (
            <th key={h} scope="col" className="px-2 py-1 text-left font-medium">
              {h}
            </th>
          ))}
        </tr>
      </thead>
      <tbody className="num text-fg-1">
        {rows.map((cells, i) => (
          <tr key={i} className="border-t border-border-1">
            {cells.map((c, j) => (
              <td key={j} className="px-2 py-1">
                {c}
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** A key of a legend: a swatch (solid or dashed) and its name. */
export function LegendItem({ color, label, dashed }: { color: string; label: string; dashed?: boolean }) {
  return (
    <span className="inline-flex items-center gap-1.5 text-[11px] text-fg-3">
      <svg width="14" height="6" aria-hidden>
        <line x1="0" y1="3" x2="14" y2="3" stroke={color} strokeWidth="2" strokeDasharray={dashed ? '3 2' : undefined} />
      </svg>
      {label}
    </span>
  );
}
