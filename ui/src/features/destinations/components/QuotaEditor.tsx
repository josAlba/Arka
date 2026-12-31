/**
 * "Limitar el espacio que usa Arka aquí" (SDD §6.11.3): a slider over a bar of the disk (what
 * Arka uses, the rest, the free space and the mark of the limit), a field in GB, the policy
 * ("Liberar las copias más antiguas" / "Dejar de guardar y avisarme") and, for a saved
 * destination, the preview of what the limit would free or block ("caben ~38 versiones de
 * shop"). Used by the wizard of a new destination and by the editor of a saved one.
 */
import { AlertTriangle, Gauge } from 'lucide-react';
import { useId } from 'react';
import { useTranslation } from 'react-i18next';
import { NumberField, Segmented, Slider, Switch } from '@/design-system/primitives';
import type { DestinationDto, DestinationQuotaDto, QuotaPreviewDto } from '@/lib/contracts-destinations';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useQuotaPreview } from '@/lib/ipc-destinations';
import { QUOTA_DEBOUNCE_MS, useDebounced } from '../hooks/useDebounced';
import { defaultQuota, diskBar, GB, quotaGb, sliderBounds } from '../model/quota';

type Disk = Pick<DestinationDto, 'totalBytes' | 'freeBytes' | 'usedByArka'>;

export function QuotaEditor({
  disk,
  destinationId,
  value,
  onChange,
  objectStorage = false,
}: {
  disk: Disk;
  /** S3: no disk to measure, the slider goes up to 5 TB. */
  objectStorage?: boolean;
  /** A saved destination: the preview of what the limit frees or blocks. */
  destinationId?: string;
  value: DestinationQuotaDto | null;
  onChange: (quota: DestinationQuotaDto | null) => void;
}) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const id = useId();
  const bounds = sliderBounds(disk, objectStorage);
  const gb = value ? quotaGb(value) : 0;
  const bar = value ? diskBar(disk, value.maxBytes) : null;
  const settled = useDebounced(value, QUOTA_DEBOUNCE_MS);
  const preview = useQuotaPreview(destinationId ?? null, destinationId ? settled : null);
  const bytes = (n: number) => formatBytes(n, locale);
  const setGb = (n: number) => value && onChange({ ...value, maxBytes: Math.max(bounds.min, Math.min(bounds.max, Math.round(n))) * GB });

  return (
    <section className="flex flex-col gap-3" data-testid="quota-editor">
      <div className="flex items-center gap-3">
        <Switch checked={value !== null} onCheckedChange={(on) => onChange(on ? defaultQuota(disk, objectStorage) : null)} label={t('quota.toggle')} />
        <span className="flex items-center gap-2 text-sm font-medium text-fg-1">
          <Gauge size={15} aria-hidden className="text-fg-3" />
          {t('quota.toggle')}
        </span>
      </div>
      {!value && <p className="text-sm text-fg-3">{t('quota.off')}</p>}
      {value && (
        <>
          {bar && (
            <div className="relative h-3 overflow-hidden rounded-full bg-hover" aria-hidden data-testid="quota-disk-bar">
              <span className="absolute inset-y-0 left-0 bg-accent" style={{ width: `${bar.arka * 100}%` }} />
              <span className="absolute inset-y-0 bg-fg-3/60" style={{ left: `${bar.arka * 100}%`, width: `${bar.others * 100}%` }} />
              <span className="absolute inset-y-[-2px] w-0.5 bg-fg-1" style={{ left: `calc(${bar.limit * 100}% - 1px)` }} />
            </div>
          )}
          {bar && (
            <p className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-fg-3">
              <span className="flex items-center gap-1.5">
                <span className="inline-block size-2 rounded-full bg-accent" aria-hidden />
                {t('quota.legend.arka', { size: bytes(disk.usedByArka) })}
              </span>
              <span className="flex items-center gap-1.5">
                <span className="inline-block size-2 rounded-full bg-fg-3/60" aria-hidden />
                {t('quota.legend.others')}
              </span>
              <span>{t('quota.legend.free', { size: bytes(disk.freeBytes ?? 0) })}</span>
              <span className="flex items-center gap-1.5">
                <span className="inline-block h-2.5 w-0.5 bg-fg-1" aria-hidden />
                {t('quota.legend.limit')}
              </span>
            </p>
          )}
          <div className="grid grid-cols-[1fr_auto] items-center gap-4">
            <Slider
              id={`${id}-slider`}
              value={gb}
              min={bounds.min}
              max={bounds.max}
              step={1}
              onChange={setGb}
              label={t('quota.slider')}
              valueText={bytes(value.maxBytes)}
              startLabel={bytes(bounds.min * GB)}
              endLabel={bytes(bounds.max * GB)}
            />
            <NumberField value={gb} onChange={setGb} min={bounds.min} max={bounds.max} suffix="GB" label={t('quota.field')} />
          </div>
          <Segmented
            label={t('quota.policy')}
            value={value.whenFull}
            onChange={(whenFull) => onChange({ ...value, whenFull })}
            options={[
              { value: 'freeOldest', label: t('quota.freeOldest') },
              { value: 'stopAndWarn', label: t('quota.stopAndWarn') },
            ]}
          />
          <p className="text-xs text-fg-3">{t(value.whenFull === 'freeOldest' ? 'quota.freeOldestHint' : 'quota.stopAndWarnHint', { percent: value.warnAtPercent })}</p>
          {preview.data && <QuotaPreview preview={preview.data} policy={value.whenFull} />}
        </>
      )}
    </section>
  );
}

function QuotaPreview({ preview: p, policy }: { preview: QuotaPreviewDto; policy: DestinationQuotaDto['whenFull'] }) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const bytes = (n: number) => formatBytes(n, locale);
  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border-1 bg-bg-1/60 p-3 text-sm" data-testid="quota-preview" aria-live="polite">
      <p className="tnum text-fg-2">{t('quota.preview.used', { used: bytes(p.usedBytes), max: bytes(p.maxBytes) })}</p>
      {p.plans.slice(0, 3).map((plan) => (
        <p key={plan.planId} className="text-fg-3">
          {t('quota.preview.fits', { count: plan.fitsVersions, plan: plan.planName })}
        </p>
      ))}
      {policy === 'freeOldest' && p.wouldFree.length > 0 && (
        <p className="flex items-center gap-2 text-warn">
          <AlertTriangle size={14} aria-hidden />
          {t('quota.preview.wouldFree', { count: p.wouldFree.length, size: bytes(p.freedBytes) })}
        </p>
      )}
      {policy === 'stopAndWarn' &&
        p.blockedPlans.map((plan) => (
          <p key={plan.planId} className="flex items-center gap-2 text-warn">
            <AlertTriangle size={14} aria-hidden />
            {t('quota.preview.blocked', { plan: plan.planName })}
          </p>
        ))}
      {p.exceededAfter && <p className="text-err">{t('quota.preview.exceeded')}</p>}
    </div>
  );
}
