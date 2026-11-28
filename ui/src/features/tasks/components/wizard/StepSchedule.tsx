/** Step 3 — when: days + time, every N hours, advanced cron or manual, with the next 5 runs live. */
import { CalendarClock, Clock3, Hand, Repeat, Terminal, Usb } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, spring, stagger } from '@/design-system/motion';
import { Field, NumberField, Segmented, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useSchedulePreview } from '@/lib/ipc';
import { describeSchedule, draftToSchedule, ISO_DAYS, weekdayName, type IsoDay, type ScheduleDraft } from '@/lib/schedule';
import type { WizardIssue } from '../../model/validation';
import { StepHeader } from './StepHeader';

const HOUR_CHOICES = [1, 2, 3, 4, 6, 8, 12, 24];
const pad = (n: number) => String(n).padStart(2, '0');

/** Switching mode keeps what can be kept (the time of day). */
function switchMode(current: ScheduleDraft, mode: ScheduleDraft['mode']): ScheduleDraft {
  if (current.mode === mode) return current;
  const hour = current.mode === 'weekly' ? current.hour : 3;
  const minute = current.mode === 'weekly' ? current.minute : 15;
  switch (mode) {
    case 'weekly':
      return { mode, days: [...ISO_DAYS], hour, minute };
    case 'interval':
      return { mode, hours: 6 };
    case 'cron':
      return { mode, expression: describeCron(current) };
    case 'manual':
      return { mode };
    case 'whenConnected':
      return { mode, minIntervalHours: 12 };
  }
}

function describeCron(current: ScheduleDraft): string {
  const s = draftToSchedule(current);
  return s.kind === 'cron' ? s.expression : '15 3 * * *';
}

export function StepSchedule({
  schedule,
  onChange,
  issues,
  removable,
}: {
  schedule: ScheduleDraft;
  onChange: (schedule: ScheduleDraft) => void;
  issues: WizardIssue[];
  /** The source is on a removable volume (its name): «Al conectarlo» is offered (SDD §6.3.1). */
  removable?: string | null;
}) {
  const { t, i18n } = useTranslation();
  const { t: td } = useTranslation('destinations');
  const dto = draftToSchedule(schedule);
  const valid = issues.length === 0;
  const preview = useSchedulePreview(valid ? dto : null);

  // With «Al conectarlo» there are five modes: the selector takes the whole width.
  const wide = Boolean(removable) || schedule.mode === 'whenConnected';
  const modes = (
    <Segmented
      stretch
      label={t('tasks.wizard.schedule.modeLabel')}
      value={schedule.mode}
      onChange={(mode) => onChange(switchMode(schedule, mode))}
      options={[
        { value: 'weekly', label: t('tasks.wizard.schedule.modes.weekly'), icon: <CalendarClock size={14} aria-hidden /> },
        { value: 'interval', label: t('tasks.wizard.schedule.modes.interval'), icon: <Repeat size={14} aria-hidden /> },
        { value: 'cron', label: t('tasks.wizard.schedule.modes.cron'), icon: <Terminal size={14} aria-hidden /> },
        { value: 'manual', label: t('tasks.wizard.schedule.modes.manual'), icon: <Hand size={14} aria-hidden /> },
        ...(removable || schedule.mode === 'whenConnected'
          ? [{ value: 'whenConnected' as const, label: td('schedule.whenConnected'), icon: <Usb size={14} aria-hidden /> }]
          : []),
      ]}
    />
  );

  return (
    <div>
      <StepHeader title={t('tasks.wizard.schedule.title')} />
      {wide && <div className="mb-5">{modes}</div>}
      <div className="grid grid-cols-[minmax(0,1.25fr)_minmax(0,1fr)] gap-6">
        <div className="flex flex-col gap-5">
          {!wide && modes}
          <div className="min-h-[188px] rounded-lg border border-border-1 bg-bg-2/60 p-5">
            {schedule.mode === 'weekly' && <WeeklyEditor draft={schedule} onChange={onChange} issues={issues} />}
            {schedule.mode === 'interval' && <IntervalEditor draft={schedule} onChange={onChange} />}
            {schedule.mode === 'cron' && <CronEditor draft={schedule} onChange={onChange} issues={issues} />}
            {schedule.mode === 'whenConnected' && (
              <div className="flex flex-col gap-4" data-testid="when-connected-editor">
                <p className="flex max-w-[52ch] items-start gap-3 text-sm leading-relaxed text-fg-2">
                  <Usb size={18} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
                  {td('schedule.whenConnectedBody', { label: removable ?? '' })}
                </p>
                <div className="flex items-center gap-3">
                  <NumberField
                    value={schedule.minIntervalHours}
                    min={1}
                    max={720}
                    onChange={(h) => onChange({ mode: 'whenConnected', minIntervalHours: h })}
                    label={td('schedule.minInterval')}
                  />
                  <span className="text-sm text-fg-2">{td('schedule.hours')}</span>
                </div>
              </div>
            )}
            {schedule.mode === 'manual' && (
              <p className="flex max-w-[52ch] items-start gap-3 text-sm leading-relaxed text-fg-2">
                <Hand size={18} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
                {t('tasks.wizard.schedule.manualBody')}
              </p>
            )}
          </div>
          <div className="rounded-md border border-border-1 px-4 py-3">
            <p className="text-xs text-fg-3">{t('tasks.wizard.schedule.readable')}</p>
            <AnimatePresence mode="wait" initial={false}>
              <motion.p
                key={valid ? describeSchedule(dto, t, i18n.language) : 'invalid'}
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={smooth}
                className={cx('mt-1 text-lg font-semibold tracking-[-0.01em]', valid ? 'text-fg-1' : 'text-fg-3')}
              >
                {valid ? describeSchedule(dto, t, i18n.language) : t(`tasks.wizard.issues.${issues[0] ?? 'cronSyntax'}`)}
              </motion.p>
            </AnimatePresence>
          </div>
        </div>
        <NextRuns
          runs={valid ? (preview.data ?? []) : []}
          manual={schedule.mode === 'manual'}
          {...(schedule.mode === 'whenConnected' ? { emptyText: td('schedule.nextWhenConnected', { label: removable ?? '' }) } : {})}
        />
      </div>
    </div>
  );
}

function WeeklyEditor({ draft, onChange, issues }: { draft: Extract<ScheduleDraft, { mode: 'weekly' }>; onChange: (d: ScheduleDraft) => void; issues: WizardIssue[] }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const toggle = (d: IsoDay) => {
    const has = draft.days.includes(d);
    onChange({ ...draft, days: has ? draft.days.filter((x) => x !== d) : [...draft.days, d].sort((a, b) => a - b) });
  };
  return (
    <div className="flex flex-col gap-5">
      <Field
        label={t('tasks.wizard.schedule.days')}
        error={issues.includes('noDays') ? t('tasks.wizard.issues.noDays') : null}
        aside={
          <span className="flex gap-2 text-xs">
            <button type="button" className="text-info hover:underline" onClick={() => onChange({ ...draft, days: [...ISO_DAYS] })}>
              {t('tasks.wizard.schedule.everyDay')}
            </button>
            <button type="button" className="text-info hover:underline" onClick={() => onChange({ ...draft, days: [1, 2, 3, 4, 5] })}>
              {t('tasks.wizard.schedule.workdays')}
            </button>
          </span>
        }
      >
        {({ describedBy }) => (
          <div role="group" aria-describedby={describedBy} className="flex gap-1.5">
            {ISO_DAYS.map((d) => {
              const on = draft.days.includes(d);
              return (
                <button
                  key={d}
                  type="button"
                  aria-pressed={on}
                  aria-label={weekdayName(d, locale, 'long')}
                  onClick={() => toggle(d)}
                  className={cx(
                    'grid size-10 place-items-center rounded-full border text-sm font-semibold capitalize transition-[background-color,border-color,color,transform] duration-150 active:scale-95',
                    on ? 'border-accent bg-accent text-accent-fg' : 'border-border-2 text-fg-2 hover:border-fg-3 hover:text-fg-1',
                  )}
                >
                  {weekdayName(d, locale, 'narrow')}
                </button>
              );
            })}
          </div>
        )}
      </Field>
      <Field label={t('tasks.wizard.schedule.time')}>
        {({ id, describedBy }) => (
          <div className="w-36">
            <TextInput
              id={id}
              aria-describedby={describedBy}
              type="time"
              mono
              value={`${pad(draft.hour)}:${pad(draft.minute)}`}
              onChange={(e) => {
                const [h, m] = e.target.value.split(':').map(Number);
                if (h !== undefined && m !== undefined && Number.isFinite(h) && Number.isFinite(m)) onChange({ ...draft, hour: h, minute: m });
              }}
            />
          </div>
        )}
      </Field>
    </div>
  );
}

function IntervalEditor({ draft, onChange }: { draft: Extract<ScheduleDraft, { mode: 'interval' }>; onChange: (d: ScheduleDraft) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const unit = new Intl.NumberFormat(locale, { style: 'unit', unit: 'hour', unitDisplay: 'narrow' });
  const hours = Math.max(1, Math.round(draft.hours));
  return (
    <div className="flex flex-col gap-5">
      <Field label={t('tasks.wizard.schedule.every')}>
        {({ id, describedBy }) => (
          <div className="flex items-center gap-3">
            <NumberField
              id={id}
              describedBy={describedBy}
              value={hours}
              min={1}
              max={168}
              onChange={(h) => onChange({ mode: 'interval', hours: h })}
              label={t('tasks.wizard.schedule.every')}
            />
            <span className="text-sm text-fg-2">{t('tasks.wizard.schedule.hours', { count: hours })}</span>
          </div>
        )}
      </Field>
      <div className="flex flex-wrap gap-1.5">
        {HOUR_CHOICES.map((h) => (
          <button
            key={h}
            type="button"
            aria-pressed={hours === h}
            onClick={() => onChange({ mode: 'interval', hours: h })}
            className={cx(
              'num h-8 min-w-11 rounded-full border px-3 text-sm transition-colors duration-150',
              hours === h ? 'border-accent bg-tint-ok text-ok' : 'border-border-2 text-fg-2 hover:text-fg-1',
            )}
          >
            {unit.format(h)}
          </button>
        ))}
      </div>
    </div>
  );
}

function CronEditor({ draft, onChange, issues }: { draft: Extract<ScheduleDraft, { mode: 'cron' }>; onChange: (d: ScheduleDraft) => void; issues: WizardIssue[] }) {
  const { t } = useTranslation();
  return (
    <Field label={t('tasks.wizard.schedule.cron')} hint={t('tasks.wizard.schedule.cronHint')} error={issues[0] ? t(`tasks.wizard.issues.${issues[0]}`) : null}>
      {({ id, describedBy, invalid }) => (
        <TextInput
          id={id}
          aria-describedby={describedBy}
          aria-invalid={invalid || undefined}
          mono
          spellCheck={false}
          value={draft.expression}
          onChange={(e) => onChange({ mode: 'cron', expression: e.target.value })}
          className="h-10 text-md"
        />
      )}
    </Field>
  );
}

function NextRuns({ runs, manual, emptyText }: { runs: string[]; manual: boolean; emptyText?: string }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(30_000);
  const { reduced } = useMotionPreference();
  const date = new Intl.DateTimeFormat(locale, { weekday: 'long', day: 'numeric', month: 'long' });
  const time = new Intl.DateTimeFormat(locale, { hour: '2-digit', minute: '2-digit' });
  return (
    <section className="rounded-lg border border-border-1 bg-bg-2 p-5" aria-live="polite">
      <h3 className="flex items-center gap-2 text-sm font-semibold">
        <Clock3 size={15} className="text-ok" aria-hidden />
        {t('tasks.wizard.schedule.next')}
      </h3>
      {runs.length === 0 ? (
        <p className="mt-6 text-sm text-fg-3">{emptyText ?? (manual ? t('tasks.wizard.schedule.manualBody') : t('tasks.wizard.schedule.nextEmpty'))}</p>
      ) : (
        <ol className="relative mt-4 flex flex-col">
          <span aria-hidden className="absolute top-3 bottom-3 left-[5px] w-px bg-border-2" />
          <AnimatePresence initial={false} mode="popLayout">
            {runs.map((iso, i) => (
              <motion.li
                key={iso}
                layout={!reduced}
                initial={{ opacity: 0, x: reduced ? 0 : 10 }}
                animate={{ opacity: 1, x: 0 }}
                exit={{ opacity: 0, x: reduced ? 0 : -10 }}
                transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(i, stagger.listMax) * stagger.list }}
                className="relative flex items-center gap-4 py-2.5 pl-6"
              >
                <span
                  aria-hidden
                  className={cx('absolute left-0 size-[11px] rounded-full border-2', i === 0 ? 'border-accent bg-accent' : 'border-border-2 bg-bg-2')}
                />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm text-fg-1 first-letter:uppercase">{date.format(Date.parse(iso))}</span>
                  <span className="text-xs text-fg-3">{formatRelative(iso, now, locale)}</span>
                </span>
                <span className={cx('num text-lg font-semibold', i === 0 ? 'text-ok' : 'text-fg-2')}>{time.format(Date.parse(iso))}</span>
              </motion.li>
            ))}
          </AnimatePresence>
        </ol>
      )}
    </section>
  );
}
