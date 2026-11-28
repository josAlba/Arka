/** Small pieces shared by the report, search and compare views of the version index. */
import { Check, CircleCheck, CircleSlash, Copy, FileDiff, FileMinus, FilePen, FilePlus, Ghost, Lock, type LucideIcon } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Badge, Tooltip } from '@/design-system/primitives';
import { TONE_COLOR } from '@/design-system/tone';
import type { FileChange, IndexFileStatus } from '@/lib/contracts';
import { useClipboard } from '../../hooks/useClipboard';
import { CHANGE_TONE, FILE_STATUS_TONE } from '../../model/index-format';
import { shortHash } from '../../model/rows';

const STATUS_ICON: Record<IndexFileStatus, LucideIcon> = {
  stored: CircleCheck,
  skipped: CircleSlash,
  vanished: Ghost,
  unreadable: Lock,
  changed: FileDiff,
};

/** Status of a file in the index: icon + text, never colour alone. */
export function FileStatusBadge({ status, note, compact }: { status: IndexFileStatus; note?: string | undefined; compact?: boolean }) {
  const { t } = useTranslation();
  const Icon = STATUS_ICON[status];
  const tone = FILE_STATUS_TONE[status];
  const label = t(`catalog.index.status.${status}`);
  const badge =
    compact && status === 'stored' ? (
      <span className="inline-flex items-center gap-1 text-[11px] text-fg-3" data-file-status={status}>
        <Icon size={11} aria-hidden style={{ color: TONE_COLOR[tone] }} />
        {label}
      </span>
    ) : (
      <span data-file-status={status} className="inline-flex">
        <Badge tone={tone} icon={<Icon size={11} aria-hidden />} className="h-5 px-2 text-[11px]">
          {label}
        </Badge>
      </span>
    );
  return note ? <Tooltip content={note}>{badge}</Tooltip> : badge;
}

const CHANGE_ICON: Record<FileChange, LucideIcon> = { added: FilePlus, modified: FilePen, removed: FileMinus };

export function ChangeBadge({ change }: { change: FileChange }) {
  const { t } = useTranslation();
  const Icon = CHANGE_ICON[change];
  return (
    <span data-change={change} className="inline-flex">
      <Badge tone={CHANGE_TONE[change]} icon={<Icon size={11} aria-hidden />} className="h-5 px-2 text-[11px]">
        {t(`catalog.index.compare.change.${change}`)}
      </Badge>
    </span>
  );
}

/** "9f2c…e41a" with a copy button (full hash in the tooltip). */
export function HashChip({ sha, label, className }: { sha: string | undefined; label: string; className?: string }) {
  const { t } = useTranslation();
  const { copied, copy } = useClipboard();
  if (!sha) return <span className={cx('num text-[11px] text-fg-3', className)}>—</span>;
  return (
    <Tooltip content={copied ? t('common.copied') : sha}>
      <button
        type="button"
        onClick={(e) => {
          e.stopPropagation();
          copy(sha);
        }}
        aria-label={label}
        className={cx('num inline-flex w-fit items-center gap-1 rounded-sm px-1 py-0.5 text-[11px] text-fg-2 hover:bg-hover hover:text-fg-1', className)}
      >
        {shortHash(sha)}
        {copied ? <Check size={10} className="text-ok" aria-hidden /> : <Copy size={10} className="text-fg-3" aria-hidden />}
      </button>
    </Tooltip>
  );
}

/** Heading of a block inside a view ("Fases", "Por tipo"). */
export function SectionTitle({ children, aside }: { children: ReactNode; aside?: ReactNode }) {
  return (
    <div className="mb-3 flex items-baseline justify-between gap-3">
      <h3 className="text-sm font-semibold text-fg-1">{children}</h3>
      {aside && <span className="text-xs text-fg-3">{aside}</span>}
    </div>
  );
}

/** A friendly empty state with an icon (old versions, nothing found…). */
export function EmptyNote({ icon, title, body, className }: { icon: ReactNode; title?: string; body: string; className?: string }) {
  return (
    <div className={cx('flex items-start gap-3 rounded-md border border-dashed border-border-2 bg-bg-0/40 px-4 py-4', className)}>
      <span className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-md bg-hover text-fg-2">{icon}</span>
      <div className="min-w-0">
        {title && <p className="text-sm font-medium text-fg-1">{title}</p>}
        <p className={cx('text-sm leading-relaxed text-fg-3', title && 'mt-0.5')}>{body}</p>
      </div>
    </div>
  );
}
