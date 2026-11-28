/**
 * Ajustes → Condiciones, Informe y Email (SDD §10.13, §10.14): the general run conditions and
 * the wake-up (with what this system allows and the power and network now), the periodic
 * report and its channels, and the SMTP server with its password in the keychain and the
 * alerts that go by e-mail.
 */
import { AlertTriangle, BatteryCharging, BatteryLow, Check, KeyRound, Mail, Send, Signal, Wifi } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, NumberField, Segmented, Switch, TextInput } from '@/design-system/primitives';
import { Row, Section } from '@/features/settings/components/Section';
import type { DailySettingsDto, EmailAlertPrefsDto, EmailSecurity, EmailServerInput, ReportScheduleDto } from '@/lib/contracts-daily';
import { errorText } from '@/lib/errors';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDailySettings, useSendReportNow, useSetEmailPassword, useTestEmail, useUpdateDailySettings } from '@/lib/ipc-daily';
import { weekdayName, type IsoDay } from '@/lib/schedule';
import { useToasts } from '@/shell/toasts';
import { navigate } from '@/app/router';
import { useCatalogUi } from '@/features/catalog/store';
import { ConditionsFields } from './ConditionsEditor';

function useDaily() {
  const settings = useDailySettings();
  const update = useUpdateDailySettings();
  const toast = useToasts((s) => s.push);
  const { t } = useTranslation();
  const save = (input: Parameters<typeof update.mutate>[0], ok?: string) =>
    update.mutate(input, {
      onSuccess: () => ok && toast({ tone: 'ok', text: ok }),
      onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
    });
  return { settings: settings.data, save, pending: update.isPending };
}

export function ConditionsSection() {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const { settings, save } = useDaily();
  if (!settings) return null;
  return (
    <Section id="conditions" title={tt('settings.sections.conditions')}>
      <Row label={t('settings.conditionsTitle')} hint={t('settings.conditionsHint')} stacked>
        <div className="mt-3">
          <ConditionsFields value={settings.conditions} onChange={(conditions) => save({ conditions })} idPrefix={t('settings.conditionsTitle')} />
        </div>
      </Row>
      <PowerNow settings={settings} />
      <Row
        label={t('settings.wake')}
        hint={
          <>
            <span>{t('settings.wakeHint')}</span>
            <span
              data-testid="wake-state"
              className={
                settings.capabilities.wake === 'supported' || settings.capabilities.wake === 'unknown'
                  ? 'mt-1 flex items-start gap-1.5 text-fg-3'
                  : 'mt-1 flex items-start gap-1.5 text-warn'
              }
            >
              {settings.capabilities.wake === 'supported' ? <Check size={13} className="mt-0.5 shrink-0" aria-hidden /> : <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden />}
              {settings.capabilities.wakeMessage ?? t(`settings.wakeState.${settings.capabilities.wake}`)}
            </span>
          </>
        }
        control={<Switch checked={settings.wakeForCopies} onCheckedChange={(v) => save({ wakeForCopies: v })} label={t('settings.wake')} />}
      />
    </Section>
  );
}

function PowerNow({ settings }: { settings: DailySettingsDto }) {
  const { t } = useTranslation('daily');
  const p = settings.power;
  const chip = 'inline-flex h-7 items-center gap-1.5 rounded-full border border-border-2 bg-bg-1 px-2.5 text-xs text-fg-1';
  return (
    <Row label={t('settings.now')}>
      <ul className="mt-2 flex flex-wrap gap-2" data-testid="power-now">
        <li className={chip}>
          {p.onBattery ? <BatteryLow size={13} className="text-warn" aria-hidden /> : <BatteryCharging size={13} className="text-ok" aria-hidden />}
          {p.onBattery === undefined ? t('settings.power.noBattery') : t(p.onBattery ? 'settings.power.battery' : 'settings.power.ac')}
        </li>
        <li className={chip}>
          <Signal size={13} className={p.network === 'metered' ? 'text-warn' : 'text-fg-3'} aria-hidden />
          {t(`settings.network.${p.network}`)}
        </li>
        <li className={chip}>
          <Wifi size={13} className="text-fg-3" aria-hidden />
          {p.ssid ? t('settings.ssid', { name: p.ssid }) : t('settings.ssidUnknown')}
        </li>
      </ul>
    </Row>
  );
}

const WEEKDAYS: IsoDay[] = [1, 2, 3, 4, 5, 6, 7];

export function ReportSection() {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const { settings, save } = useDaily();
  const send = useSendReportNow();
  const toast = useToasts((s) => s.push);
  if (!settings) return null;
  const r = settings.report;
  const set = (patch: Partial<ReportScheduleDto>) => save({ report: { ...r, ...patch } });
  const time = `${String(r.hour).padStart(2, '0')}:${String(r.minute).padStart(2, '0')}`;
  return (
    <Section id="report" title={tt('settings.sections.report')}>
      <Row
        label={t('settings.reportEnabled')}
        hint={
          <>
            <span>{t('settings.reportHint')}</span>
            {settings.nextReportAt && r.enabled && (
              <span className="mt-1 block text-fg-2" data-testid="next-report">
                {t('settings.nextReport', { date: formatDateTime(settings.nextReportAt, locale) })}
              </span>
            )}
          </>
        }
        control={<Switch checked={r.enabled} onCheckedChange={(enabled) => set({ enabled })} label={t('settings.reportEnabled')} />}
      />
      <Row label={t('settings.frequency')} stacked>
        <div className="mt-1 flex flex-wrap items-end gap-4">
          <Segmented
            label={t('settings.frequency')}
            value={r.frequency}
            onChange={(frequency) => set({ frequency })}
            options={[
              { value: 'daily', label: t('settings.daily') },
              { value: 'weekly', label: t('settings.weekly') },
              { value: 'monthly', label: t('settings.monthly') },
            ]}
          />
          {r.frequency === 'weekly' && (
            <label className="flex flex-col gap-1 text-xs text-fg-2">
              {t('settings.weekday')}
              <select
                className="h-8 rounded-sm border border-border-2 bg-bg-1 px-2 text-sm text-fg-1"
                value={r.weekday}
                onChange={(e) => set({ weekday: Number(e.target.value) })}
              >
                {WEEKDAYS.map((d) => (
                  <option key={d} value={d}>
                    {weekdayName(d, locale, 'long')}
                  </option>
                ))}
              </select>
            </label>
          )}
          {r.frequency === 'monthly' && (
            <label className="flex flex-col gap-1 text-xs text-fg-2">
              {t('settings.dayOfMonth')}
              <NumberField value={r.dayOfMonth} min={1} max={28} onChange={(dayOfMonth) => set({ dayOfMonth })} label={t('settings.dayOfMonth')} />
            </label>
          )}
          <label className="flex flex-col gap-1 text-xs text-fg-2">
            {t('settings.time')}
            <input
              type="time"
              className="h-8 rounded-sm border border-border-2 bg-bg-1 px-2 font-mono text-sm text-fg-1"
              value={time}
              onChange={(e) => {
                const [h, m] = e.target.value.split(':').map(Number);
                if (h !== undefined && m !== undefined && !Number.isNaN(h) && !Number.isNaN(m)) set({ hour: h, minute: m });
              }}
            />
          </label>
        </div>
      </Row>
      <Row label={t('settings.channels')}>
        <div className="mt-2 flex flex-wrap gap-5">
          {(['notify', 'email', 'webhook'] as const).map((c) => (
            <label key={c} className="flex items-center gap-2 text-sm text-fg-1">
              <Switch checked={r[c]} onCheckedChange={(v) => set({ [c]: v })} label={t(`settings.channel${c === 'notify' ? 'Notify' : c === 'email' ? 'Email' : 'Webhook'}`)} />
              {t(`settings.channel${c === 'notify' ? 'Notify' : c === 'email' ? 'Email' : 'Webhook'}`)}
            </label>
          ))}
        </div>
        <div className="mt-4 flex items-center gap-2">
          <Button
            size="sm"
            icon={<Send size={13} aria-hidden />}
            disabled={send.isPending}
            onClick={() =>
              send.mutate(undefined, {
                onSuccess: (errors) =>
                  toast(errors.length === 0 ? { tone: 'ok', text: t('settings.sent') } : { tone: 'warn', text: t('settings.sentWithErrors', { errors: errors.join('; ') }) }),
                onError: (e) => toast({ tone: 'err', text: errorText(tt, e) }),
              })
            }
          >
            {t('settings.sendNow')}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              useCatalogUi.getState().setTab('report');
              navigate('catalog');
            }}
          >
            {t('settings.viewReport')}
          </Button>
        </div>
      </Row>
    </Section>
  );
}

const ALERT_KINDS: (keyof EmailAlertPrefsDto)[] = ['runFailed', 'restoreFailed', 'lowSpace', 'hostKeyChanged', 'verificationFailed', 'runSucceeded'];

function emptyServer(): EmailServerInput {
  return { host: '', port: 587, security: 'starttls', from: '', to: [] };
}

/** Ajustes → Email, restarted whenever the stored server changes. */
export function EmailSection() {
  const settings = useDailySettings();
  const stored = settings.data?.email;
  return <EmailForm key={JSON.stringify(stored ?? null)} />;
}

function EmailForm() {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const { settings, save, pending } = useDaily();
  const setPassword = useSetEmailPassword();
  const test = useTestEmail();
  const toast = useToasts((s) => s.push);
  const stored = settings?.email;
  // The form starts from what is stored; a save (new `stored`) restarts it (`key` below).
  const [draft, setDraft] = useState<EmailServerInput>(() =>
    stored ? { host: stored.host, port: stored.port, security: stored.security, ...(stored.user ? { user: stored.user } : {}), from: stored.from, to: stored.to } : emptyServer(),
  );
  const [recipients, setRecipients] = useState(() => stored?.to.join(', ') ?? '');
  const [password, setPasswordDraft] = useState('');
  if (!settings) return null;
  const to = recipients
    .split(/[,;\s]+/)
    .map((a) => a.trim())
    .filter(Boolean);
  const fail = (e: unknown) => toast({ tone: 'err', text: tt('toast.commandFailed', { message: errorText(tt, e) }) });
  const field = 'h-8';
  return (
    <Section id="email" title={tt('settings.sections.email')}>
      <Row label={t('settings.emailTitle')} hint={t('settings.emailHint')} stacked>
        <div className="mt-2 grid grid-cols-[minmax(0,1fr)_120px] gap-3">
          <label className="flex flex-col gap-1 text-xs text-fg-2">
            {t('settings.host')}
            <TextInput className={field} value={draft.host} placeholder="smtp.ejemplo.com" onChange={(e) => setDraft({ ...draft, host: e.target.value })} />
          </label>
          <label className="flex flex-col gap-1 text-xs text-fg-2">
            {t('settings.port')}
            <NumberField value={draft.port} min={1} max={65535} onChange={(port) => setDraft({ ...draft, port })} label={t('settings.port')} />
          </label>
        </div>
        <div className="mt-3 flex flex-col gap-1 text-xs text-fg-2">
          {t('settings.security')}
          <Segmented<EmailSecurity>
            label={t('settings.security')}
            value={draft.security}
            onChange={(security) => setDraft({ ...draft, security, port: security === 'tls' ? 465 : security === 'starttls' ? 587 : draft.port })}
            options={[
              { value: 'starttls', label: t('settings.starttls') },
              { value: 'tls', label: t('settings.tls') },
              { value: 'none', label: t('settings.none') },
            ]}
          />
          {draft.security === 'none' && (
            <p role="alert" className="mt-1 flex items-start gap-1.5 text-warn">
              <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden />
              {t('settings.noneWarning')}
            </p>
          )}
        </div>
        <div className="mt-3 grid grid-cols-2 gap-3">
          <label className="flex flex-col gap-1 text-xs text-fg-2">
            {t('settings.user')}
            <TextInput
              className={field}
              value={draft.user ?? ''}
              onChange={(e) => {
                const rest = { ...draft };
                delete rest.user;
                setDraft(e.target.value ? { ...rest, user: e.target.value } : rest);
              }}
            />
          </label>
          <label className="flex flex-col gap-1 text-xs text-fg-2">
            {t('settings.from')}
            <TextInput className={field} type="email" value={draft.from} placeholder="arka@ejemplo.com" onChange={(e) => setDraft({ ...draft, from: e.target.value })} />
          </label>
        </div>
        <label className="mt-3 flex flex-col gap-1 text-xs text-fg-2">
          {t('settings.to')}
          <TextInput className={field} value={recipients} placeholder={t('settings.toPlaceholder')} onChange={(e) => setRecipients(e.target.value)} />
        </label>
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <Button size="sm" variant="primary" disabled={pending || !draft.host || !draft.from || to.length === 0} onClick={() => save({ email: { ...draft, to } }, t('settings.saved'))}>
            {t('settings.saveEmail')}
          </Button>
          {stored && (
            <Button size="sm" variant="ghost" onClick={() => save({ clearEmail: true })}>
              {t('settings.removeEmail')}
            </Button>
          )}
        </div>
      </Row>
      {stored && (
        <Row label={t('settings.password')} hint={stored.passwordSet ? t('settings.passwordSet') : undefined}>
          <div className="mt-2 flex items-center gap-2">
            <TextInput
              type="password"
              autoComplete="new-password"
              className="h-8 w-64"
              value={password}
              aria-label={t('settings.password')}
              leading={<KeyRound size={13} />}
              onChange={(e) => setPasswordDraft(e.target.value)}
            />
            <Button
              size="sm"
              disabled={password === '' || setPassword.isPending}
              onClick={() => setPassword.mutate(password, { onSuccess: () => setPasswordDraft(''), onError: fail })}
            >
              {stored.passwordSet ? t('settings.passwordReplace') : t('settings.passwordSave')}
            </Button>
            {stored.passwordSet && (
              <Button size="sm" variant="ghost" onClick={() => setPassword.mutate(null, { onError: fail })}>
                {t('settings.passwordForget')}
              </Button>
            )}
          </div>
        </Row>
      )}
      {stored && (
        <Row label={t('settings.alertsTitle')}>
          <div className="mt-2 grid grid-cols-2 gap-x-6 gap-y-2">
            {ALERT_KINDS.map((k) => (
              <label key={k} className="flex items-center gap-2 text-sm text-fg-1">
                <Switch
                  checked={settings.emailAlerts[k]}
                  onCheckedChange={(v) => save({ emailAlerts: { ...settings.emailAlerts, [k]: v } })}
                  label={t(`settings.alerts.${k}`)}
                />
                {t(`settings.alerts.${k}`)}
              </label>
            ))}
          </div>
          <div className="mt-4">
            <Button
              size="sm"
              icon={<Mail size={13} aria-hidden />}
              disabled={test.isPending}
              onClick={() =>
                test.mutate(undefined, {
                  onSuccess: (sent) => toast({ tone: 'ok', text: t('settings.testSent', { to: sent.join(', ') }) }),
                  onError: fail,
                })
              }
            >
              {t('settings.test')}
            </Button>
          </div>
        </Row>
      )}
    </Section>
  );
}
