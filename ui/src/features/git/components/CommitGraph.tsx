/**
 * The commit graph (SDD §14.10, "estilo GitKraken"): one row per commit, virtualised, with
 * its branch and tag pills on the left, the lanes (a coloured column per branch, curves at
 * merges and forks) and a round node with the initials of the author. `HEAD` has a halo
 * that springs to its new row when it moves; commits that arrive (a pull, a fetch) enter
 * from above. With reduced motion: fades only.
 */
import { useVirtualizer } from '@tanstack/react-virtual';
import { GitMerge, Tag } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { memo, useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { GitCommitDto, GitRefDto } from '@/lib/contracts-git';
import { shortId } from '@/lib/contracts-git';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { initials, laneColor } from '../model/colors';
import type { LaneRow } from '../model/lanes';
import { checkoutName } from '../model/refs';

export const ROW = 34;
const LANE = 18;
const PAD = 12;
const NODE_R = 9;

const x = (lane: number) => PAD + lane * LANE;

function Segments({ row }: { row: LaneRow }) {
  const mid = ROW / 2;
  const path = (from: number, to: number, y0: number, y1: number) =>
    from === to ? `M${x(from)} ${y0} L${x(to)} ${y1}` : `M${x(from)} ${y0} C${x(from)} ${(y0 + y1) / 2} ${x(to)} ${(y0 + y1) / 2} ${x(to)} ${y1}`;
  return (
    <>
      {row.top.map((s, i) => (
        <path key={`t${i}`} d={path(s.from, s.to, 0, mid)} stroke={laneColor(s.color)} strokeWidth={2} fill="none" strokeLinecap="round" />
      ))}
      {row.bottom.map((s, i) => (
        <path key={`b${i}`} d={path(s.from, s.to, mid, ROW)} stroke={laneColor(s.color)} strokeWidth={2} fill="none" strokeLinecap="round" />
      ))}
    </>
  );
}

const Pills = memo(function Pills({ refs, headBranch, onCheckout }: { refs: GitRefDto[]; headBranch: string | undefined; onCheckout?: (branch: string) => void }) {
  const { t } = useTranslation('git');
  return (
    <span className="flex min-w-0 flex-nowrap items-center justify-end gap-1 overflow-hidden">
      {refs.slice(0, 2).map((r) => {
        const target = checkoutName(r);
        const current = r.kind === 'local' && r.name === headBranch;
        return (
          <span
            key={`${r.kind}:${r.name}`}
            role={target && onCheckout ? 'button' : undefined}
            tabIndex={target && onCheckout ? 0 : undefined}
            title={target && onCheckout ? `${r.name} · ${t('graph.checkoutHint')}` : r.name}
            onDoubleClick={target && onCheckout ? () => onCheckout(target) : undefined}
            onKeyDown={target && onCheckout ? (e) => e.key === 'Enter' && onCheckout(target) : undefined}
            data-ref={r.name}
            data-kind={r.kind}
            className={`inline-flex max-w-[92px] shrink-0 items-center gap-1 truncate rounded-full border px-2 py-px text-[11px] font-medium ${
              current ? 'border-transparent bg-accent text-accent-fg' : r.kind === 'tag' ? 'border-border-2 text-fg-2' : r.kind === 'remote' ? 'border-dashed border-border-2 text-fg-2' : 'border-border-2 bg-bg-2 text-fg-1'
            }`}
          >
            {r.kind === 'tag' && <Tag size={10} aria-label={t('graph.tag')} />}
            <span className="truncate">{r.name}</span>
          </span>
        );
      })}
      {refs.length > 2 && (
        <span className="shrink-0 text-[11px] text-fg-3" title={refs.slice(2).map((r) => r.name).join(', ')}>
          +{refs.length - 2}
        </span>
      )}
    </span>
  );
});

export interface CommitGraphProps {
  commits: GitCommitDto[];
  rows: LaneRow[];
  width: number;
  refs: Map<string, GitRefDto[]>;
  head: string | undefined;
  headBranch: string | undefined;
  selected: string | null;
  hasMore: boolean;
  loadingMore: boolean;
  onSelect(id: string): void;
  onLoadMore(): void;
  onCheckout?: (branch: string) => void;
}

export function CommitGraph({ commits, rows, width, refs, head, headBranch, selected, hasMore, loadingMore, onSelect, onLoadMore, onCheckout }: CommitGraphProps) {
  const { t } = useTranslation('git');
  const { reduced } = useMotionPreference();
  const locale = useLocale();
  const now = useNow();
  const scroller = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtual = useVirtualizer({ count: commits.length, getScrollElement: () => scroller.current, estimateSize: () => ROW, overscan: 12 });
  const items = virtual.getVirtualItems();
  const last = items.at(-1)?.index ?? 0;
  useEffect(() => {
    if (hasMore && !loadingMore && last >= commits.length - 20) onLoadMore();
  }, [last, commits.length, hasMore, loadingMore, onLoadMore]);

  // Commits that were not there before enter from above (a pull or a fetch).
  const known = useRef<Set<string> | null>(null);
  const fresh = useMemo(() => {
    const before = known.current;
    const ids = new Set(commits.map((c) => c.id));
    const out = before ? new Set([...ids].filter((id) => !before.has(id))) : new Set<string>();
    known.current = ids;
    return out;
  }, [commits]);

  const graphWidth = PAD * 2 + Math.max(1, width) * LANE;
  const headIndex = head ? commits.findIndex((c) => c.id === head) : -1;
  const headRow = headIndex >= 0 ? rows[headIndex] : undefined;

  return (
    <div ref={scroller} className="min-h-0 flex-1 overflow-auto" role="grid" aria-label={t('graph.label')} aria-rowcount={commits.length} data-testid="git-graph">
      <div className="relative" style={{ height: virtual.getTotalSize() + (hasMore ? ROW : 0) }}>
        {headRow && (
          <motion.div
            aria-hidden
            data-testid="git-head-halo"
            className="pointer-events-none absolute z-10 rounded-full"
            style={{ width: NODE_R * 2 + 10, height: NODE_R * 2 + 10, left: 212 + x(headRow.lane) - NODE_R - 5, top: ROW / 2 - NODE_R - 5, boxShadow: `0 0 0 2px ${laneColor(headRow.color)}`, background: `color-mix(in oklab, ${laneColor(headRow.color)} 22%, transparent)` }}
            initial={false}
            animate={{ y: headIndex * ROW }}
            transition={reduced ? { duration: 0 } : spring.snappy}
          />
        )}
        <AnimatePresence initial={false}>
          {items.map((item) => {
            const commit = commits[item.index];
            const row = rows[item.index];
            if (!commit || !row) return null;
            const isHead = commit.id === head;
            const isSelected = commit.id === selected;
            const color = laneColor(row.color);
            const isFresh = fresh.has(commit.id);
            return (
              <motion.div
                key={commit.id}
                role="row"
                aria-rowindex={item.index + 1}
                aria-selected={isSelected}
                data-commit={commit.id}
                data-head={isHead || undefined}
                tabIndex={isSelected || (selected === null && item.index === 0) ? 0 : -1}
                onClick={() => onSelect(commit.id)}
                onKeyDown={(e) => {
                  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                    e.preventDefault();
                    const next = commits[item.index + (e.key === 'ArrowDown' ? 1 : -1)];
                    if (next) {
                      onSelect(next.id);
                      virtual.scrollToIndex(item.index + (e.key === 'ArrowDown' ? 1 : -1));
                      requestAnimationFrame(() => scroller.current?.querySelector<HTMLElement>(`[data-commit="${next.id}"]`)?.focus());
                    }
                  }
                }}
                initial={isFresh ? (reduced ? { opacity: 0 } : { opacity: 0, y: item.start - ROW }) : false}
                animate={{ opacity: 1, y: item.start }}
                transition={reduced ? reducedPreset : spring.soft}
                className={`absolute inset-x-0 top-0 flex cursor-default items-center gap-3 pr-4 text-sm outline-none focus-visible:bg-hover ${isSelected ? 'bg-hover' : 'hover:bg-hover/60'}`}
                style={{ height: ROW }}
              >
                <span className="flex w-[200px] shrink-0 justify-end pl-2">
                  <Pills refs={refs.get(commit.id) ?? []} headBranch={headBranch} {...(onCheckout ? { onCheckout } : {})} />
                </span>
                <svg width={graphWidth} height={ROW} className="shrink-0 overflow-visible" aria-hidden>
                  <Segments row={row} />
                  {row.merge ? (
                    <circle cx={x(row.lane)} cy={ROW / 2} r={5} fill="var(--bg-1)" stroke={color} strokeWidth={2.5} />
                  ) : (
                    <g>
                      <circle cx={x(row.lane)} cy={ROW / 2} r={NODE_R} fill={color} />
                      <text x={x(row.lane)} y={ROW / 2 + 3} textAnchor="middle" fontSize="8" fontWeight="700" fill="var(--bg-0)">
                        {initials(commit.authorName)}
                      </text>
                    </g>
                  )}
                </svg>
                <span className={`min-w-0 flex-1 truncate ${row.merge ? 'text-fg-2' : 'text-fg-1'}`}>
                  {row.merge && <GitMerge size={12} className="mr-1 inline text-fg-3" aria-label={t('graph.merge')} />}
                  {commit.summary}
                </span>
                <span className="hidden w-32 shrink-0 truncate text-xs text-fg-3 lg:block">{commit.authorName}</span>
                <span className="w-24 shrink-0 text-right text-xs text-fg-3" title={new Date(commit.authoredAt).toLocaleString(locale)}>
                  {formatRelative(commit.authoredAt, now, locale)}
                </span>
                <span className="num w-16 shrink-0 text-right text-xs text-fg-3">{shortId(commit.id)}</span>
              </motion.div>
            );
          })}
        </AnimatePresence>
        {hasMore && (
          <p className="absolute inset-x-0 px-5 text-xs text-fg-3" style={{ top: virtual.getTotalSize(), height: ROW, lineHeight: `${ROW}px` }}>
            {t('graph.more')}
          </p>
        )}
      </div>
    </div>
  );
}
