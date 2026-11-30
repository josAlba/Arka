/**
 * The backup mode of a files task in the wizard (SDD §14.4, step *Opciones*): two selectable
 * cards, «Copia completa (zip)» (the default) and «Incremental deduplicada». The incremental one
 * is *recommended* for a large source (over 5 GB or 10 000 files of the selection preview) but
 * never selected by itself. When editing, it says what changing the mode implies.
 */
import { Archive, Layers, Sparkles } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { NumberField } from '@/design-system/primitives';
import { cx } from '@/design-system/cx';
import type { BackupOptionsDto } from '@/lib/contracts';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { DEFAULT_FULL_READ_DAYS, ESTIMATE_VERSIONS, estimateModes, recommendIncremental, type VersionFormat } from '../model';

export function ModePicker({
  options,
  onChange,
  sourceBytes,
  sourceFiles,
  original,
}: {
  options: BackupOptionsDto;
  onChange: (options: Partial<BackupOptionsDto>) => void;
  /** Of the selection preview (the step *Recurso*), or the last copy when editing. */
  sourceBytes: number | undefined;
  sourceFiles: number | undefined;
  /** Editing: the mode the task has now. */
  original?: VersionFormat;
}) {
  const { t } = useTranslation('incremental');
  const locale = useLocale();
  const format: VersionFormat = options.format ?? 'zip';
  const recommended = recommendIncremental('files', {
    bytes: sourceBytes,
    files: sourceFiles,
  });
  const estimate = sourceBytes !== undefined && sourceBytes > 0 ? estimateModes(sourceBytes, options) : undefined;
  const choose = (next: VersionFormat) =>
    onChange(
      next === 'dedup'
        ? {
            format: 'dedup',
            fullReadEveryDays: options.fullReadEveryDays ?? DEFAULT_FULL_READ_DAYS,
          }
        : { format: 'zip', fullReadEveryDays: undefined },
    );
  const changed = original !== undefined && original !== format;

  return (
    <section className="rounded-lg border border-border-1 bg-bg-2/60 p-5" data-testid="mode-picker">
      <h3 className="text-sm font-semibold" id="mode-picker-title">
        {t('mode.title')}
      </h3>
      <div role="radiogroup" aria-labelledby="mode-picker-title" className="mt-3 grid grid-cols-2 gap-3">
        <ModeCard value="zip" checked={format === 'zip'} onSelect={choose} icon={<Archive size={16} aria-hidden />} title={t('mode.zip')} hint={t('mode.zipHint')} />
        <ModeCard
          value="dedup"
          checked={format === 'dedup'}
          onSelect={choose}
          icon={<Layers size={16} aria-hidden />}
          title={t('mode.dedup')}
          hint={`${t('mode.dedupHint')} ${t('mode.dedupTool')}`}
          tag={
            recommended ? (
              <span
                className="inline-flex items-center gap-1 rounded-full bg-[var(--tint-ok)] px-2 py-0.5 text-[11px] font-medium text-ok"
                title={t('mode.recommendedWhy')}
                data-testid="mode-recommended"
              >
                <Sparkles size={11} aria-hidden />
                {t('mode.recommended')}
              </span>
            ) : undefined
          }
        />
      </div>
      {estimate && recommended && (
        <p className="num mt-3 text-xs text-fg-2" data-testid="mode-estimate">
          {t('mode.estimate', {
            versions: ESTIMATE_VERSIONS,
            zip: formatBytes(estimate.zipBytes, locale),
            dedup: formatBytes(estimate.incrementalBytes, locale),
          })}
          <span className="text-fg-3"> · {t('mode.estimateNote')}</span>
        </p>
      )}
      {changed && (
        <p className="mt-3 rounded-md border border-border-1 bg-bg-1 px-3 py-2 text-xs leading-snug text-fg-2" role="note" data-testid="mode-change-note">
          {t('mode.changeNext')} {format === 'dedup' ? t('mode.changeToDedup') : t('mode.changeToZip')}
        </p>
      )}
      {format === 'dedup' && (
        <div className="mt-4 flex items-center justify-between gap-4 border-t border-border-1 pt-4">
          <div className="min-w-0">
            <p className="text-sm text-fg-1">{t('mode.fullRead')}</p>
            <p className="mt-0.5 max-w-[48ch] text-xs leading-snug text-fg-3">{t('mode.fullReadHint')}</p>
          </div>
          <NumberField
            value={options.fullReadEveryDays ?? DEFAULT_FULL_READ_DAYS}
            min={1}
            max={365}
            suffix={t('mode.fullReadUnit')}
            onChange={(v) => onChange({ fullReadEveryDays: v })}
            label={t('mode.fullRead')}
          />
        </div>
      )}
    </section>
  );
}

function ModeCard({
  value,
  checked,
  onSelect,
  icon,
  title,
  hint,
  tag,
}: {
  value: VersionFormat;
  checked: boolean;
  onSelect: (v: VersionFormat) => void;
  icon: ReactNode;
  title: string;
  hint: string;
  tag?: ReactNode;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={checked}
      data-testid={`mode-${value}`}
      onClick={() => onSelect(value)}
      className={cx(
        'flex min-w-0 flex-col items-start gap-2 rounded-md border p-4 text-left transition-colors duration-150',
        checked ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 bg-bg-1 hover:bg-hover',
      )}
    >
      <span className="flex w-full items-center gap-2">
        <span className={cx('grid size-7 shrink-0 place-items-center rounded-md', checked ? 'bg-info text-bg-0' : 'bg-hover text-fg-2')}>{icon}</span>
        <span className="min-w-0 flex-1 text-sm font-medium text-fg-1">{title}</span>
        <span aria-hidden className={cx('grid size-4 shrink-0 place-items-center rounded-full border', checked ? 'border-info' : 'border-border-2')}>
          {checked && <span className="size-2 rounded-full bg-info" />}
        </span>
      </span>
      {tag}
      <span className="text-xs leading-snug text-fg-3">{hint}</span>
    </button>
  );
}
