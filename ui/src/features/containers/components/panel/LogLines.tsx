/**
 * The lines of a log stream, virtualized (up to 5 000). Error output is marked with an icon
 * and a label, not only with colour. It follows the end while the user is there and stops
 * as soon as they scroll up ("Ir al final" brings it back).
 */
import { useVirtualizer } from '@tanstack/react-virtual';
import { ArrowDownToLine, TriangleAlert } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button } from '@/design-system/primitives';
import type { LogLine } from '@/lib/log-ring';

const ROW_H = 20;
/** Within this distance of the bottom the list keeps following the new lines. */
const STICK_PX = 24;

export function LogLines({ lines, showTimestamps, emptyText }: { lines: readonly LogLine[]; showTimestamps: boolean; emptyText: string }) {
  const { t } = useTranslation('containers');
  const scrollRef = useRef<HTMLDivElement>(null);
  const [stuck, setStuck] = useState(true);
  const stuckRef = useRef(true);
  // eslint-disable-next-line react-hooks/incompatible-library -- TanStack Virtual instance, read during render only
  const virtualizer = useVirtualizer({
    count: lines.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_H,
    getItemKey: (i) => lines[i]?.id ?? i,
    overscan: 24,
  });

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    const atEnd = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_PX;
    stuckRef.current = atEnd;
    setStuck(atEnd);
  };

  const lastId = lines.at(-1)?.id;
  useLayoutEffect(() => {
    if (stuckRef.current && lines.length > 0) virtualizer.scrollToIndex(lines.length - 1, { align: 'end' });
  }, [lastId, lines.length, virtualizer]);

  // A new filter or stream starts at the end again.
  useEffect(() => {
    if (lines.length === 0) {
      stuckRef.current = true;
      setStuck(true);
    }
  }, [lines.length]);

  const jump = () => {
    stuckRef.current = true;
    setStuck(true);
    virtualizer.scrollToIndex(lines.length - 1, { align: 'end' });
  };

  return (
    <div className="relative min-h-0 flex-1 overflow-hidden rounded-md border border-border-1 bg-bg-0">
      <div
        ref={scrollRef}
        onScroll={onScroll}
        className="h-full overflow-auto overscroll-contain font-mono text-[12px] leading-[20px]"
        role="log"
        aria-label={t('logs.list')}
        aria-live="off"
        tabIndex={0}
        data-testid="container-logs-lines"
      >
        {lines.length === 0 ? (
          <p className="grid h-full place-items-center font-sans text-sm text-fg-3">{emptyText}</p>
        ) : (
          <div className="relative min-w-full" style={{ height: virtualizer.getTotalSize() }}>
            {virtualizer.getVirtualItems().map((item) => {
              const line = lines[item.index];
              if (!line) return null;
              const err = line.stream === 'stderr';
              return (
                <div
                  key={item.key}
                  data-stream={line.stream}
                  className={cx(
                    'absolute left-0 flex min-w-full items-center gap-2 border-l-2 pr-4 pl-2.5 whitespace-pre',
                    err ? 'border-[var(--line-err)] bg-tint-err text-fg-1' : 'border-transparent text-fg-2',
                  )}
                  style={{ top: 0, height: ROW_H, transform: `translateY(${item.start}px)` }}
                >
                  {showTimestamps && line.ts && <span className="shrink-0 text-fg-3">{line.ts.replace('T', ' ').replace(/\.\d+Z$/, '')}</span>}
                  {err ? (
                    <span className="inline-flex w-9 shrink-0 items-center gap-0.5 text-[10.5px] font-semibold text-err uppercase" title={t('logs.stderr')}>
                      <TriangleAlert size={10} aria-hidden />
                      <span aria-label={t('logs.stderr')}>{t('logs.stderrShort')}</span>
                    </span>
                  ) : (
                    <span className="w-9 shrink-0" aria-hidden />
                  )}
                  <span>{line.text}</span>
                </div>
              );
            })}
          </div>
        )}
      </div>
      {!stuck && lines.length > 0 && (
        <Button size="sm" variant="secondary" className="absolute right-4 bottom-3 shadow-float" icon={<ArrowDownToLine size={13} />} onClick={jump}>
          {t('logs.jump')}
        </Button>
      )}
    </div>
  );
}
