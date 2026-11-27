import { RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, IconButton, NumberField, Slider } from '@/design-system/primitives';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import type { SettingsDto } from '@/lib/contracts';
import { useCapabilities, useServers } from '@/lib/ipc';
import type { useSaveSettings } from '../hooks/useSaveSettings';
import { CONCURRENCY, LOG_DAYS, clamp, serverLimit, withServerLimit } from '../model/settings';
import { ComingSoon } from './ComingSoon';
import { Row, Section } from './Section';

type Saver = ReturnType<typeof useSaveSettings>;

export function ExecutionSection({ settings, saver }: { settings: SettingsDto; saver: Saver }) {
  const { t } = useTranslation();
  const servers = useServers().data ?? [];
  const caps = useCapabilities();
  // Local copies so sliders/steppers move instantly; the save is debounced.
  const [global, setGlobal] = useState(settings.maxConcurrentRuns);
  const [perServer, setPerServer] = useState(settings.perServerConcurrency);
  const [overrides, setOverrides] = useState(settings.serverConcurrency);
  const [logDays, setLogDays] = useState(settings.runLogRetentionDays);
  const model = { perServerConcurrency: perServer, serverConcurrency: overrides };

  return (
    <Section id="execution" title={t('settings.sections.execution')}>
      <Row label={t('settings.execution.global')} hint={t('settings.execution.globalHint')} htmlFor="settings-global" stacked>
        <div className="mt-3 flex items-start gap-5">
          <Slider
            id="settings-global"
            className="flex-1"
            min={CONCURRENCY.min}
            max={CONCURRENCY.max}
            value={global}
            label={t('settings.execution.global')}
            valueText={t('settings.execution.globalValue', { count: global })}
            startLabel={CONCURRENCY.min}
            endLabel={CONCURRENCY.max}
            onChange={(v) => {
              setGlobal(v);
              saver.saveLater('global', { maxConcurrentRuns: v });
            }}
          />
          <span className="num w-24 shrink-0 text-right text-md text-fg-1">{t('settings.execution.globalValue', { count: global })}</span>
        </div>
      </Row>
      <Row
        label={t('settings.execution.perServer')}
        hint={t('settings.execution.perServerHint')}
        control={
          <NumberField
            value={perServer}
            min={CONCURRENCY.min}
            max={CONCURRENCY.max}
            label={t('settings.execution.perServer')}
            onChange={(v) => {
              setPerServer(v);
              saver.saveLater('perServer', { perServerConcurrency: v });
            }}
          />
        }
      />
      <Row
        label={
          <span className="inline-flex items-center gap-2">
            {t('settings.execution.overrides')}
            {!caps.serverConcurrencyOverrides && <ComingSoon />}
          </span>
        }
        hint={t('settings.execution.overridesHint')}
        stacked
      >
        {servers.length === 0 ? (
          <p className="mt-2 text-xs text-fg-3">{t('settings.execution.noServers')}</p>
        ) : (
          <ul className="mt-3 grid grid-cols-2 gap-x-6 gap-y-1.5">
            {servers.map((s) => {
              const custom = overrides[s.id] !== undefined;
              const set = (v: number) => {
                const next = withServerLimit(model, s.id, v);
                setOverrides(next);
                saver.saveLater('overrides', { serverConcurrency: next });
              };
              return (
                <li key={s.id} className="flex h-9 items-center gap-2.5">
                  <HealthDot health={s.health} label={t(`health.${s.health}`)} />
                  <span className="min-w-0 flex-1 truncate text-sm text-fg-1">{s.name}</span>
                  {custom && (
                    <>
                      <Badge tone="info" className="h-5 px-2 text-[11px]">
                        {t('settings.execution.custom')}
                      </Badge>
                      <IconButton size="sm" label={t('settings.execution.reset')} icon={<RotateCcw size={13} />} onClick={() => set(perServer)} />
                    </>
                  )}
                  <NumberField
                    value={serverLimit(model, s.id)}
                    min={CONCURRENCY.min}
                    max={CONCURRENCY.max}
                    label={t('settings.execution.limitFor', { name: s.name })}
                    disabled={!caps.serverConcurrencyOverrides}
                    onChange={set}
                  />
                </li>
              );
            })}
          </ul>
        )}
      </Row>
      <Row
        label={t('settings.execution.logs')}
        hint={t('settings.execution.logsHint')}
        control={
          caps.runLogRetention && logDays !== undefined ? (
            <NumberField
              value={logDays}
              min={LOG_DAYS.min}
              max={LOG_DAYS.max}
              suffix={t('settings.execution.days')}
              label={t('settings.execution.logs')}
              onChange={(v) => {
                const days = clamp(v, LOG_DAYS.min, LOG_DAYS.max);
                setLogDays(days);
                saver.saveLater('logs', { runLogRetentionDays: days });
              }}
            />
          ) : (
            <ComingSoon />
          )
        }
      />
    </Section>
  );
}
