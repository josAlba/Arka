/**
 * Periodic verification of the versions (RF-22): on/off, every N days, the quiet
 * hours, the last and next pass, and "Verificar todo ahora" with its progress.
 */
import { ShieldCheck } from 'lucide-react';
import { motion } from 'motion/react';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Button, INPUT_CLASS, NumberField, Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { cx } from '@/design-system/cx';
import type { SettingsDto } from '@/lib/contracts';
import type { VerificationStatusDto } from '@/lib/contracts-ops';
import { errorText } from '@/lib/errors';
import { formatDateTime } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useSettings } from '@/lib/ipc';
import { useStartVerification } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';
import type { useSaveSettings } from '../hooks/useSaveSettings';
import { VERIFY_DAYS, clamp, isAnyHour, passFraction } from '../model/settings';
import { Row, Section } from './Section';

type Saver = ReturnType<typeof useSaveSettings>;
const HOURS = Array.from({ length: 24 }, (_, h) => h);

export function VerificationSection({ verification: v, saver }: { verification: VerificationStatusDto; saver: Saver }) {
  const { t } = useTranslation();
  const [days, setDays] = useState(v.everyDays);
  const schedule = { enabled: v.enabled, everyDays: days, windowStartHour: v.windowStartHour, windowEndHour: v.windowEndHour };
  const save = (patch: Partial<typeof schedule>) => saver.save({ verification: { ...v, ...schedule, ...patch } });

  return (
    <Section id="verification" title={t('settings.sections.verification')}>
      <Row
        label={t('ops.verification.enabled')}
        hint={t('ops.verification.enabledHint')}
        control={<Switch checked={v.enabled} label={t('ops.verification.enabled')} onCheckedChange={(enabled) => save({ enabled })} />}
      />
      <Row
        label={t('ops.verification.every')}
        hint={t('ops.verification.everyHint')}
        control={
          <NumberField
            value={days}
            min={VERIFY_DAYS.min}
            max={VERIFY_DAYS.max}
            suffix={t('ops.verification.days')}
            label={t('ops.verification.every')}
            disabled={!v.enabled}
            onChange={(n) => {
              const next = clamp(n, VERIFY_DAYS.min, VERIFY_DAYS.max);
              setDays(next);
              saver.saveLater('verifyDays', { verification: { ...v, ...schedule, everyDays: next } });
            }}
          />
        }
      />
      <Row
        label={t('ops.verification.window')}
        hint={isAnyHour(v.windowStartHour, v.windowEndHour) ? t('ops.verification.anyHour') : t('ops.verification.windowHint')}
        control={
          <div className="flex items-center gap-2">
            <HourSelect label={t('ops.verification.from')} value={v.windowStartHour} disabled={!v.enabled} onChange={(h) => save({ windowStartHour: h })} />
            <span aria-hidden className="text-fg-3">
              –
            </span>
            <HourSelect label={t('ops.verification.to')} value={v.windowEndHour} disabled={!v.enabled} onChange={(h) => save({ windowEndHour: h })} />
          </div>
        }
      />
      <PassRow verification={v} />
    </Section>
  );
}

function HourSelect({ label, value, onChange, disabled }: { label: string; value: number; onChange: (hour: number) => void; disabled: boolean }) {
  const { t } = useTranslation();
  return (
    <label className="flex items-center gap-1.5 text-xs text-fg-3">
      {label}
      <select
        aria-label={label}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(Number(e.target.value))}
        className={cx(INPUT_CLASS, 'num w-[78px] pr-1')}
      >
        {HOURS.map((h) => (
          <option key={h} value={h}>
            {t('ops.verification.hour', { hour: String(h).padStart(2, '0') })}
          </option>
        ))}
      </select>
    </label>
  );
}

function PassRow({ verification: v }: { verification: VerificationStatusDto }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const toast = useToasts((s) => s.push);
  const start = useStartVerification();
  const settings = useSettings();
  const refetch = settings.refetch;

  // The pass reports its progress in the settings: refresh them while it runs.
  useEffect(() => {
    if (!v.running) return;
    const id = setInterval(() => void refetch(), 1_000);
    return () => clearInterval(id);
  }, [v.running, refetch]);

  const facts: [string, string][] = [
    [t('ops.verification.last'), v.lastPassAt ? formatDateTime(v.lastPassAt, locale) : t('ops.verification.never')],
    [t('ops.verification.next'), v.nextPassAt && v.enabled ? formatDateTime(v.nextPassAt, locale) : '—'],
  ];
  const fraction = passFraction(v.checked, v.total);
  return (
    <Row
      label={
        <span className="flex gap-6">
          {facts.map(([k, val]) => (
            <span key={k} className="flex flex-col">
              <span className="text-xs font-normal text-fg-3">{k}</span>
              <span className="num mt-0.5 text-sm text-fg-1">{val}</span>
            </span>
          ))}
        </span>
      }
      control={
        <Button
          icon={<ShieldCheck size={14} aria-hidden />}
          disabled={v.running || start.isPending}
          onClick={() =>
            start.mutate(undefined, {
              onSuccess: (started) => toast({ tone: started ? 'info' : 'neutral', text: started ? t('ops.verification.started') : t('ops.verification.alreadyRunning') }),
              onError: (e) => toast({ tone: 'err', text: t('ops.verification.failed', { message: errorText(t, e) }) }),
            })
          }
        >
          {v.running ? t('ops.verification.running', { checked: v.checked, total: v.total }) : t('ops.verification.run')}
        </Button>
      }
    >
      {v.running && (
        <div
          role="progressbar"
          aria-label={t('ops.verification.progress')}
          aria-valuemin={0}
          aria-valuemax={v.total}
          aria-valuenow={v.checked}
          className="mt-3 h-1 overflow-hidden rounded-full bg-[var(--ring-track)]"
        >
          <motion.div
            className="h-full origin-left rounded-full transfer-fill"
            initial={false}
            animate={{ scaleX: fraction }}
            transition={reduced ? reducedPreset : smooth}
          />
        </div>
      )}
    </Row>
  );
}

/** The section, once the settings carry the verification (backend support). */
export function VerificationSectionIfSupported({ settings, saver }: { settings: SettingsDto; saver: Saver }) {
  return settings.verification ? <VerificationSection verification={settings.verification} saver={saver} /> : null;
}
