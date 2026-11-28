/**
 * The four thresholds of a `LowSpacePolicy` (SDD §10.9): warning and critical, each "below
 * N % or X GB". Shared by Settings (global) and the server editor (override).
 */
import { useTranslation } from 'react-i18next';
import { NumberField } from '@/design-system/primitives';
import type { LowSpacePolicyDto } from '@/lib/contracts-alerts';
import { policyValid } from '@/lib/space';

const GB = 1_000_000_000;

export function PolicyFields({ value, onChange, idPrefix }: { value: LowSpacePolicyDto; onChange: (next: LowSpacePolicyDto) => void; idPrefix: string }) {
  const { t } = useTranslation('alerts');
  const invalid = !policyValid(value);
  const row = (level: 'low' | 'critical') => {
    const percentKey = level === 'low' ? 'lowPercent' : 'criticalPercent';
    const bytesKey = level === 'low' ? 'lowBytes' : 'criticalBytes';
    return (
      <div className="flex flex-wrap items-center gap-2 text-sm text-fg-2" data-testid={`${idPrefix}-${level}`}>
        <span className="w-16 font-medium text-fg-1">{t(`settings.${level}`)}</span>
        <span>{t('settings.percent')}</span>
        <NumberField
          id={`${idPrefix}-${level}-percent`}
          label={`${t(`settings.${level}`)} %`}
          value={value[percentKey]}
          min={0}
          max={100}
          suffix="%"
          invalid={invalid}
          onChange={(n) => onChange({ ...value, [percentKey]: n })}
        />
        <span>{t('settings.bytes')}</span>
        <NumberField
          id={`${idPrefix}-${level}-gb`}
          label={`${t(`settings.${level}`)} ${t('settings.gb')}`}
          value={Math.round(value[bytesKey] / GB)}
          min={0}
          max={100_000}
          suffix={t('settings.gb')}
          invalid={invalid}
          onChange={(n) => onChange({ ...value, [bytesKey]: n * GB })}
        />
      </div>
    );
  };
  return (
    <div className="flex flex-col gap-2">
      {row('low')}
      {row('critical')}
      {invalid && (
        <p role="alert" className="text-xs text-err">
          {t('settings.invalid')}
        </p>
      )}
    </div>
  );
}
