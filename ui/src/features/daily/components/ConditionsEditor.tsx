/**
 * Run conditions (SDD §10.13): only on AC power, not on metered networks and an optional list
 * of Wi-Fi networks. Used for the general ones (Ajustes) and the override of a task.
 */
import { BatteryCharging, Plus, Signal, Wifi, X } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, Switch, TextInput } from '@/design-system/primitives';
import type { RunConditionsInput } from '@/lib/contracts-daily';

export function ConditionsFields({ value, onChange, idPrefix }: { value: RunConditionsInput; onChange: (c: RunConditionsInput) => void; idPrefix: string }) {
  const { t } = useTranslation('daily');
  const [ssid, setSsid] = useState('');
  const addSsid = () => {
    const name = ssid.trim();
    if (!name || value.ssids.includes(name) || name.length > 32) return;
    onChange({ ...value, ssids: [...value.ssids, name] });
    setSsid('');
  };
  return (
    <div className="flex flex-col gap-3">
      <Row icon={<BatteryCharging size={15} />} title={t('conditions.acPowerOnly')} hint={t('conditions.acPowerOnlyHint')}>
        <Switch checked={value.acPowerOnly} onCheckedChange={(v) => onChange({ ...value, acPowerOnly: v })} label={`${idPrefix} ${t('conditions.acPowerOnly')}`} />
      </Row>
      <Row icon={<Signal size={15} />} title={t('conditions.avoidMetered')} hint={t('conditions.avoidMeteredHint')}>
        <Switch checked={value.avoidMetered} onCheckedChange={(v) => onChange({ ...value, avoidMetered: v })} label={`${idPrefix} ${t('conditions.avoidMetered')}`} />
      </Row>
      <div className="rounded-md border border-border-1 bg-bg-2/60 p-3">
        <div className="flex items-center gap-3">
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-hover text-fg-2" aria-hidden>
            <Wifi size={15} />
          </span>
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium text-fg-1">{t('conditions.ssids')}</p>
            <p className="text-xs text-fg-3">{t('conditions.ssidsHint')}</p>
          </div>
        </div>
        <ul className="mt-2 flex flex-wrap gap-1.5" aria-label={t('conditions.ssids')}>
          {value.ssids.map((name) => (
            <li key={name} className="inline-flex h-7 items-center gap-1 rounded-full border border-border-2 bg-bg-1 pr-1 pl-2.5 text-xs text-fg-1">
              {name}
              <IconButton label={t('conditions.removeSsid', { name })} onClick={() => onChange({ ...value, ssids: value.ssids.filter((s) => s !== name) })} icon={<X size={12} />} />
            </li>
          ))}
        </ul>
        <div className="mt-2 flex items-center gap-2">
          <TextInput
            value={ssid}
            maxLength={32}
            placeholder={t('conditions.ssidPlaceholder')}
            aria-label={`${idPrefix} ${t('conditions.ssidPlaceholder')}`}
            onChange={(e) => setSsid(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault();
                addSsid();
              }
            }}
            className="w-56"
          />
          <Button size="sm" icon={<Plus size={13} aria-hidden />} onClick={addSsid} disabled={ssid.trim() === ''}>
            {t('conditions.addSsid')}
          </Button>
        </div>
      </div>
    </div>
  );
}

function Row({ icon, title, hint, children }: { icon: React.ReactNode; title: string; hint: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center gap-3 rounded-md border border-border-1 bg-bg-2/60 p-3">
      <span className="grid size-7 shrink-0 place-items-center rounded-md bg-hover text-fg-2" aria-hidden>
        {icon}
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium text-fg-1">{title}</p>
        <p className="text-xs text-fg-3">{hint}</p>
      </div>
      {children}
    </div>
  );
}

/** The override of a task: the general ones, or its own. */
export function TaskConditions({ value, onChange }: { value: RunConditionsInput | undefined; onChange: (c: RunConditionsInput | null) => void }) {
  const { t } = useTranslation('daily');
  const own = value !== undefined;
  return (
    <section className="rounded-lg border border-border-1 bg-bg-2/60 p-5" aria-labelledby="conditions-title">
      <div className="flex items-start justify-between gap-4">
        <div>
          <h3 id="conditions-title" className="text-sm font-semibold text-fg-1">
            {t('conditions.title')}
          </h3>
          <p className="mt-0.5 max-w-[60ch] text-xs leading-snug text-fg-3">{t('conditions.hint')}</p>
        </div>
        <div role="radiogroup" aria-label={t('conditions.title')} className="flex shrink-0 gap-1">
          {[false, true].map((o) => (
            <button
              key={String(o)}
              type="button"
              role="radio"
              aria-checked={own === o}
              onClick={() => onChange(o ? (value ?? { acPowerOnly: true, avoidMetered: false, ssids: [] }) : null)}
              className={
                own === o
                  ? 'h-8 rounded-sm border border-border-2 bg-hover px-2.5 text-xs font-medium text-fg-1'
                  : 'h-8 rounded-sm border border-transparent px-2.5 text-xs text-fg-2 hover:bg-hover'
              }
            >
              {t(o ? 'conditions.useOwn' : 'conditions.useGeneral')}
            </button>
          ))}
        </div>
      </div>
      {value && (
        <div className="mt-4">
          <ConditionsFields value={value} onChange={onChange} idPrefix={t('conditions.useOwn')} />
        </div>
      )}
    </section>
  );
}
