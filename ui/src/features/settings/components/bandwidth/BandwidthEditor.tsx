/**
 * The editor of a bandwidth policy (SDD §10.17): upload and download limits outside the
 * windows and up to 16 time windows (days, from, to and their own limits). Rates in MB/s;
 * an empty field is no limit. Shared by Ajustes → Red, destinations and servers.
 */
import { Plus, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, IconButton, INPUT_CLASS } from '@/design-system/primitives';
import { MAX_WINDOWS, hasDay, officeHours, policyOf, toggleDay, validatePolicy, type PolicyDraft, type WindowDraft } from '../../model/bandwidth';
import { rateText } from '../../model/bandwidth';
import { useLocale } from '@/lib/hooks';

const DAYS = [0, 1, 2, 3, 4, 5, 6] as const;

export function BandwidthEditor({ value, onChange }: { value: PolicyDraft; onChange: (draft: PolicyDraft) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const errors = validatePolicy(policyOf(value));
  const error = (field: string) => {
    const e = errors.find((x) => x.field === field);
    return e ? t(`settings.bandwidth.errors.${e.error}`) : null;
  };
  const setWindow = (i: number, patch: Partial<WindowDraft>) =>
    onChange({ ...value, windows: value.windows.map((w, j) => (j === i ? { ...w, ...patch } : w)) });
  const addWindow = () => {
    const w = officeHours();
    onChange({
      ...value,
      windows: [...value.windows, { days: w.days, from: w.from, to: w.to, upload: rateText(w.upload, locale), download: '' }],
    });
  };

  return (
    <div className="flex flex-col gap-5" data-testid="bandwidth-editor">
      <p className="text-xs leading-relaxed text-fg-3">{t('settings.bandwidth.intro')}</p>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-2 text-sm font-medium text-fg-1">{t('settings.bandwidth.base')}</legend>
        <div className="grid grid-cols-2 gap-3">
          <RateInput label={t('settings.bandwidth.upload')} value={value.upload} error={error('upload')} onChange={(upload) => onChange({ ...value, upload })} testId="bandwidth-upload" />
          <RateInput label={t('settings.bandwidth.download')} value={value.download} error={error('download')} onChange={(download) => onChange({ ...value, download })} testId="bandwidth-download" />
        </div>
        <p className="text-xs text-fg-3">{t('settings.bandwidth.rateHint')}</p>
      </fieldset>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium text-fg-1">{t('settings.bandwidth.windows')}</legend>
        <p className="text-xs text-fg-3">{t('settings.bandwidth.windowsHint')}</p>
        <ul className="flex flex-col gap-2">
          {value.windows.map((w, i) => (
            <li key={i} className="flex flex-col gap-2 rounded-sm border border-border-1 p-3" data-testid="bandwidth-window">
              <div className="flex flex-wrap items-center gap-3">
                <div role="group" aria-label={t('settings.bandwidth.days')} className="flex gap-1">
                  {DAYS.map((d) => {
                    const on = hasDay(w.days, d);
                    return (
                      <button
                        key={d}
                        type="button"
                        aria-pressed={on}
                        aria-label={t(`settings.bandwidth.dayLong.d${d}`)}
                        onClick={() => setWindow(i, { days: toggleDay(w.days, d) })}
                        className={cx(
                          'size-7 rounded-sm border text-xs font-medium transition-colors duration-150',
                          on ? 'border-transparent bg-accent text-accent-fg' : 'border-border-2 text-fg-2 hover:text-fg-1',
                        )}
                      >
                        {t(`settings.bandwidth.dayShort.d${d}`)}
                      </button>
                    );
                  })}
                </div>
                <label className="flex items-center gap-1.5 text-xs text-fg-2">
                  {t('settings.bandwidth.from')}
                  <input type="time" value={w.from} onChange={(e) => setWindow(i, { from: e.target.value })} className={cx(INPUT_CLASS, 'w-[6.5rem]')} />
                </label>
                <label className="flex items-center gap-1.5 text-xs text-fg-2">
                  {t('settings.bandwidth.to')}
                  <input
                    type="time"
                    value={w.to}
                    aria-invalid={Boolean(error(`windows.${i}.to`))}
                    onChange={(e) => setWindow(i, { to: e.target.value })}
                    className={cx(INPUT_CLASS, 'w-[6.5rem]')}
                  />
                </label>
                <IconButton
                  label={t('settings.bandwidth.removeWindow')}
                  icon={<Trash2 size={14} aria-hidden />}
                  onClick={() => onChange({ ...value, windows: value.windows.filter((_, j) => j !== i) })}
                  className="ml-auto"
                />
              </div>
              <div className="grid grid-cols-2 gap-3">
                <RateInput label={t('settings.bandwidth.upload')} value={w.upload} error={error(`windows.${i}.upload`)} onChange={(upload) => setWindow(i, { upload })} />
                <RateInput label={t('settings.bandwidth.download')} value={w.download} error={error(`windows.${i}.download`)} onChange={(download) => setWindow(i, { download })} />
              </div>
              {[`windows.${i}.from`, `windows.${i}.to`, `windows.${i}.days`].map((f) => {
                const message = error(f);
                return message ? (
                  <p key={f} className="text-xs text-err">
                    {message}
                  </p>
                ) : null;
              })}
            </li>
          ))}
        </ul>
        <div>
          <Button size="sm" variant="ghost" icon={<Plus size={13} aria-hidden />} disabled={value.windows.length >= MAX_WINDOWS} onClick={addWindow} data-testid="bandwidth-add-window">
            {value.windows.length === 0 ? t('settings.bandwidth.officeHours') : t('settings.bandwidth.addWindow')}
          </Button>
        </div>
      </fieldset>
    </div>
  );
}

function RateInput({ label, value, error, onChange, testId }: { label: string; value: string; error: string | null; onChange: (v: string) => void; testId?: string }) {
  const { t } = useTranslation();
  return (
    <label className="flex flex-col gap-1 text-xs text-fg-2">
      {label}
      <span className="relative">
        <input
          inputMode="decimal"
          value={value}
          placeholder={t('settings.network.unlimited')}
          aria-label={t('settings.bandwidth.rateAria', { direction: label })}
          aria-invalid={Boolean(error)}
          onChange={(e) => onChange(e.target.value)}
          className={cx(INPUT_CLASS, 'num pr-12')}
          data-testid={testId}
        />
        <span className="pointer-events-none absolute top-1/2 right-2.5 -translate-y-1/2 text-xs text-fg-3">{t('settings.bandwidth.unit')}</span>
      </span>
      {error && <span className="text-xs text-err">{error}</span>}
    </label>
  );
}
