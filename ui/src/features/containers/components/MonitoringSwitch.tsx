/**
 * The switch `[◉]` of a server (SDD §14.8): Desactivada / Al mirar / Siempre. Changing it
 * dispatches `SetContainerMonitoring` (it stays in the configuration audit).
 */
import { Eye, EyeOff, Radio } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Tooltip } from '@/design-system/primitives';
import { MONITORING_MODES, type MonitoringMode } from '@/lib/contracts-containers';

const ICON = { off: EyeOff, onDemand: Eye, always: Radio } as const;

export function MonitoringSwitch({ value, onChange, name, disabled }: { value: MonitoringMode; onChange: (mode: MonitoringMode) => void; name: string; disabled?: boolean }) {
  const { t } = useTranslation('containers');
  return (
    <div role="radiogroup" aria-label={t('monitoring.label', { name })} className="nodrag inline-flex rounded-[7px] border border-border-1 bg-bg-0/40 p-0.5">
      {MONITORING_MODES.map((mode) => {
        const Icon = ICON[mode];
        const active = mode === value;
        return (
          <Tooltip key={mode} content={t(`monitoring.${mode}`)}>
            <button
              type="button"
              role="radio"
              aria-checked={active}
              aria-label={t(`monitoring.${mode}`)}
              disabled={disabled}
              onClick={(e) => {
                e.stopPropagation();
                if (!active) onChange(mode);
              }}
              className={cx(
                'grid size-6 place-items-center rounded-[5px] transition-colors duration-150',
                active ? (mode === 'off' ? 'bg-hover text-fg-2' : 'bg-tint-ok text-ok') : 'text-fg-3 hover:bg-hover hover:text-fg-1',
              )}
            >
              <Icon size={13} aria-hidden />
            </button>
          </Tooltip>
        );
      })}
    </div>
  );
}
