/**
 * Ajustes → Prueba de restauración (SDD §10.11): on/off, every how many days, the test
 * server, and the tasks with their own frequency and test server, their last drill and the
 * next one. The scheduled drills run in the quiet hours of the verification.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { INPUT_CLASS, NumberField, Skeleton, Switch } from '@/design-system/primitives';
import { Row, Section } from '@/features/settings/components/Section';
import type { DrillSettingsDto, PlanDrillDto, SetPlanDrillInput } from '@/lib/contracts-drill';
import { errorText } from '@/lib/errors';
import { formatDateTime, formatNextRun } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useDrillSettings, useSetPlanDrill, useUpdateDrillSettings } from '@/lib/ipc-drill';
import { LoadError } from '@/shell/LoadError';
import { useToasts } from '@/shell/toasts';
import { cadenceText } from '../model/drill';

const DAYS = { min: 1, max: 365 } as const;

export function DrillSettingsSection() {
  const { t } = useTranslation();
  const settings = useDrillSettings();
  return (
    <Section id="drill" title={t('settings.sections.drill')}>
      {settings.data ? (
        <DrillSettingsBody settings={settings.data} />
      ) : settings.isError ? (
        <div className="p-5">
          <LoadError error={settings.error} onRetry={() => void settings.refetch()} />
        </div>
      ) : (
        <div className="p-5">
          <Skeleton className="h-24" />
        </div>
      )}
    </Section>
  );
}

function DrillSettingsBody({ settings: s }: { settings: DrillSettingsDto }) {
  const { t } = useTranslation('drill');
  const { t: tApp } = useTranslation();
  const update = useUpdateDrillSettings();
  const toast = useToasts((x) => x.push);
  const [days, setDays] = useState(s.everyDays);
  const hour = (h: number) => `${String(h).padStart(2, '0')}:00`;
  const save = (patch: Partial<{ enabled: boolean; everyDays: number; testServerId: string | undefined }>) => {
    const next = { enabled: s.enabled, everyDays: days, testServerId: s.testServerId, ...patch };
    update.mutate(
      { enabled: next.enabled, everyDays: next.everyDays, ...(next.testServerId ? { testServerId: next.testServerId } : {}) },
      { onError: (e) => toast({ tone: 'err', text: errorText(tApp, e) }) },
    );
  };
  return (
    <>
      <Row
        label={t('settings.enabled')}
        hint={t('settings.hint', { from: hour(s.windowStartHour), to: hour(s.windowEndHour) })}
        control={<Switch checked={s.enabled} label={t('settings.enabled')} onCheckedChange={(enabled) => save({ enabled })} />}
      />
      <Row
        label={t('settings.every')}
        control={
          <NumberField
            value={days}
            min={DAYS.min}
            max={DAYS.max}
            suffix={t('settings.days')}
            label={t('settings.every')}
            disabled={!s.enabled}
            onChange={(n) => {
              const next = Math.min(DAYS.max, Math.max(DAYS.min, Math.round(n)));
              setDays(next);
              save({ everyDays: next });
            }}
          />
        }
      />
      <Row
        label={t('settings.testServer')}
        hint={t('settings.testServerHint')}
        htmlFor="drill-test-server"
        control={
          <select
            id="drill-test-server"
            value={s.testServerId ?? ''}
            onChange={(e) => save({ testServerId: e.target.value || undefined })}
            className={cx(INPUT_CLASS, 'w-[260px]')}
          >
            <option value="">{t('settings.noTestServer')}</option>
            {s.testServers.map((c) => (
              <option key={c.serverId} value={c.serverId}>
                {c.name} · {c.engines.map((e) => (e === 'postgres' ? 'PostgreSQL' : 'MySQL')).join(', ')}
              </option>
            ))}
          </select>
        }
      />
      <Row label={t('settings.perPlan')} hint={t('settings.perPlanHint')} stacked>
        <PlanTable settings={s} />
      </Row>
    </>
  );
}

function PlanTable({ settings: s }: { settings: DrillSettingsDto }) {
  const { t } = useTranslation('drill');
  if (s.plans.length === 0) return <p className="mt-2 text-xs text-fg-3">{t('settings.noPlans')}</p>;
  return (
    <table className="mt-3 w-full text-xs" data-testid="drill-plans">
      <thead>
        <tr className="text-left text-[11px] text-fg-3">
          <th className="pb-1.5 font-medium">{t('settings.columns.plan')}</th>
          <th className="pb-1.5 font-medium">{t('settings.columns.cadence')}</th>
          <th className="pb-1.5 font-medium">{t('settings.columns.testServer')}</th>
          <th className="pb-1.5 font-medium">{t('settings.columns.last')}</th>
          <th className="pb-1.5 font-medium">{t('settings.columns.next')}</th>
        </tr>
      </thead>
      <tbody className="divide-y divide-border-1">
        {s.plans.map((p) => (
          <PlanRow key={p.planId} plan={p} settings={s} />
        ))}
      </tbody>
    </table>
  );
}

function PlanRow({ plan: p, settings: s }: { plan: PlanDrillDto; settings: DrillSettingsDto }) {
  const { t } = useTranslation('drill');
  const { t: tApp } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const set = useSetPlanDrill();
  const toast = useToasts((x) => x.push);
  const change = (patch: Partial<Pick<SetPlanDrillInput, 'cadence' | 'testServer'>>) =>
    set.mutate(
      { planId: p.planId, cadence: patch.cadence ?? p.cadence, testServer: patch.testServer ?? p.testServer },
      { onError: (e) => toast({ tone: 'err', text: errorText(tApp, e) }) },
    );
  const cadenceValue = p.cadence.mode === 'every' ? `every:${p.cadence.everyDays ?? s.everyDays}` : p.cadence.mode;
  const options = [7, 14, 30, 60, 90];
  const serverValue = p.testServer.mode === 'server' ? (p.testServer.serverId ?? '') : p.testServer.mode;
  return (
    <tr data-plan={p.planId}>
      <td className="py-2 pr-3">
        <span className="block truncate font-medium text-fg-1">{p.planName}</span>
        <span className="block truncate text-[11px] text-fg-3">{p.serverName}</span>
      </td>
      <td className="py-2 pr-3">
        <select
          aria-label={`${t('settings.columns.cadence')} · ${p.planName}`}
          value={cadenceValue}
          onChange={(e) => {
            const v = e.target.value;
            change({ cadence: v.startsWith('every:') ? { mode: 'every', everyDays: Number(v.slice(6)) } : { mode: v === 'off' ? 'off' : 'inherit' } });
          }}
          className={cx(INPUT_CLASS, 'w-[150px]')}
          title={cadenceText(t, p)}
        >
          <option value="inherit">{t('settings.cadence.inherit')}</option>
          <option value="off">{t('settings.cadence.off')}</option>
          {[...new Set([...options, ...(p.cadence.mode === 'every' && p.cadence.everyDays ? [p.cadence.everyDays] : [])])]
            .sort((a, b) => a - b)
            .map((d) => (
              <option key={d} value={`every:${d}`}>
                {t('settings.cadence.every', { days: d })}
              </option>
            ))}
        </select>
      </td>
      <td className="py-2 pr-3">
        {p.kind === 'database' ? (
          <select
            aria-label={`${t('settings.columns.testServer')} · ${p.planName}`}
            value={serverValue}
            onChange={(e) => {
              const v = e.target.value;
              change({ testServer: v === 'inherit' || v === 'none' ? { mode: v } : { mode: 'server', serverId: v } });
            }}
            className={cx(INPUT_CLASS, 'w-[150px]')}
          >
            <option value="inherit">{t('settings.testServerChoice.inherit')}</option>
            <option value="none">{t('settings.testServerChoice.none')}</option>
            {s.testServers
              .filter((c) => c.serverId !== p.serverId)
              .map((c) => (
                <option key={c.serverId} value={c.serverId}>
                  {c.name}
                </option>
              ))}
          </select>
        ) : (
          <span className="text-[11px] text-fg-3">{t('settings.filesNoServer')}</span>
        )}
      </td>
      <td className="num py-2 pr-3 text-fg-2">{p.lastDrillAt ? formatDateTime(p.lastDrillAt, locale) : t('settings.never')}</td>
      <td className="num py-2 text-fg-2">{p.nextDueAt ? formatNextRun(p.nextDueAt, now, locale) : t('settings.off')}</td>
    </tr>
  );
}
