/**
 * Step 4 — retention (SDD §7): presets + custom rules, with the 90-day
 * simulation as the centrepiece and the space it will take on this Mac.
 */
import { Info, SlidersHorizontal, TriangleAlert } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { CountUp, NumberField, Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { RetentionPolicyDto, RetentionPreviewDto } from '@/lib/contracts';
import { formatBytes, formatNumber, splitBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { PRESET_ORDER, presetOf, RETENTION_PRESETS, type RetentionPresetId } from '@/lib/retention-format';
import type { WizardIssue } from '../../model/validation';
import { RetentionTimeline } from './RetentionTimeline';
import { StepHeader } from './StepHeader';

const GB = 1e9;

/** Tiny illustration of each preset: 14 copies, which survive. */
const GLYPHS: Record<RetentionPresetId, boolean[]> = {
  basic: [0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1].map(Boolean),
  recommended: [1, 0, 0, 0, 1, 0, 0, 1, 0, 1, 1, 1, 1, 1].map(Boolean),
  limited: [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1].map(Boolean),
  all: Array.from({ length: 14 }, () => true),
  custom: [1, 0, 1, 0, 0, 1, 0, 0, 1, 0, 1, 1, 0, 1].map(Boolean),
};

export function StepRetention({
  policy,
  onChange,
  preview,
  loading,
  issues,
  editing,
  versionBytes,
}: {
  policy: RetentionPolicyDto;
  onChange: (p: RetentionPolicyDto) => void;
  preview: RetentionPreviewDto | undefined;
  loading: boolean;
  issues: WizardIssue[];
  editing: boolean;
  versionBytes: number | undefined;
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  // "Personalizado" can be chosen while the rules still equal a preset (the editor starts from them).
  const [customMode, setCustomMode] = useState(() => presetOf(policy) === 'custom');
  const preset: RetentionPresetId = customMode ? 'custom' : presetOf(policy);
  const pick = (id: RetentionPresetId) => {
    if (id === 'custom') {
      setCustomMode(true);
      return;
    }
    setCustomMode(false);
    onChange(structuredClone(RETENTION_PRESETS[id]));
  };
  const edit = (p: RetentionPolicyDto) => {
    setCustomMode(true);
    onChange(p);
  };

  return (
    <div className="flex flex-col gap-5">
      <StepHeader title={t('tasks.wizard.retention.title')} />
      <div role="radiogroup" aria-label={t('tasks.wizard.retention.presetsLabel')} className="grid grid-cols-5 gap-2.5">
        {PRESET_ORDER.map((id) => (
          <PresetCard key={id} id={id} active={preset === id} onSelect={() => pick(id)} />
        ))}
      </div>

      <section className="rounded-lg border border-border-1 bg-bg-2 px-5 pt-4 pb-3 shadow-node">
        <div className="mb-2 flex items-start justify-between gap-6">
          <div className="min-w-0">
            <h3 className="text-sm font-semibold text-fg-1">{t('tasks.wizard.retention.timelineLabel')}</h3>
            <p className="mt-0.5 text-xs leading-relaxed text-fg-3">{t('tasks.wizard.retention.timelineHint')}</p>
          </div>
          <ul className="flex shrink-0 items-center gap-4 pt-0.5 text-xs text-fg-2">
            <li className="flex items-center gap-1.5">
              <span aria-hidden className="size-2.5 rounded-full bg-accent" />
              {t('tasks.wizard.retention.kept')}
            </li>
            <li className="flex items-center gap-1.5">
              <span aria-hidden className="size-2.5 rounded-full border border-fg-3/70" />
              {t('tasks.wizard.retention.deleted')}
            </li>
          </ul>
        </div>
        <RetentionTimeline preview={preview} policy={policy} loading={loading} />
      </section>

      <div className="grid grid-cols-[minmax(0,1.35fr)_minmax(0,1fr)] gap-5">
        <RulesEditor policy={policy} onChange={edit} issues={issues} custom={preset === 'custom'} onCustomize={() => pick('custom')} />
        <Outcome preview={preview} policy={policy} editing={editing} locale={locale} versionBytes={versionBytes} />
      </div>
    </div>
  );
}

function PresetCard({ id, active, onSelect }: { id: RetentionPresetId; active: boolean; onSelect: () => void }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  return (
    <button
      type="button"
      role="radio"
      aria-checked={active}
      onClick={onSelect}
      className={cx(
        'relative flex flex-col items-start gap-2 rounded-md border p-3 text-left transition-[border-color,background-color] duration-150',
        active ? 'border-accent bg-tint-ok/40' : 'border-border-1 bg-bg-2/60 hover:border-border-2',
      )}
    >
      {active && (
        <motion.span
          layoutId="retention-preset"
          aria-hidden
          className="absolute inset-0 rounded-md ring-1 ring-accent/50"
          transition={reduced ? reducedPreset : spring.snappy}
        />
      )}
      <span className="flex gap-[3px]" aria-hidden>
        {GLYPHS[id].map((on, i) => (
          <span
            key={i}
            className={cx('size-[6px] rounded-full transition-colors duration-200', on ? (active ? 'bg-accent' : 'bg-fg-2') : 'border border-fg-3/50')}
          />
        ))}
      </span>
      <span className="text-sm font-semibold text-fg-1">{t(`tasks.wizard.retention.presets.${id}`)}</span>
      <span className="text-[11.5px] leading-snug text-fg-3">{t(`tasks.wizard.retention.presetHints.${id}`)}</span>
    </button>
  );
}

function RuleRow({
  on,
  onToggle,
  label,
  children,
  error,
  stacked,
}: {
  on: boolean;
  onToggle: (on: boolean) => void;
  label: string;
  children: ReactNode;
  error?: string | null;
  stacked?: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex min-h-10 flex-wrap items-center gap-x-3 gap-y-2 border-b border-border-1 py-2 last:border-b-0">
      <Switch checked={on} onCheckedChange={onToggle} label={t('tasks.wizard.retention.toggleRule', { rule: label })} />
      <span className={cx('min-w-0 flex-1 text-sm', on ? 'text-fg-1' : 'text-fg-3')}>{label}</span>
      <div
        className={cx(
          'transition-opacity duration-150',
          stacked ? 'grid w-full grid-cols-4 gap-2 pl-[42px]' : 'flex items-center gap-2',
          !on && 'pointer-events-none opacity-35',
        )}
        aria-hidden={!on}
      >
        {children}
      </div>
      {error && <p className="w-full pl-[42px] text-xs text-err">{error}</p>}
    </div>
  );
}

function RulesEditor({
  policy,
  onChange,
  issues,
  custom,
  onCustomize,
}: {
  policy: RetentionPolicyDto;
  onChange: (p: RetentionPolicyDto) => void;
  issues: WizardIssue[];
  custom: boolean;
  onCustomize: () => void;
}) {
  const { t } = useTranslation();
  const set = (patch: Partial<RetentionPolicyDto>) => {
    const next: RetentionPolicyDto = { ...policy, ...patch };
    for (const k of ['keepLast', 'keepWithinDays', 'gfs', 'maxTotalBytes'] as const) if (next[k] === undefined) delete next[k];
    onChange(next);
  };
  const gfs = policy.gfs;
  const err = (i: WizardIssue) => (issues.includes(i) ? t(`tasks.wizard.issues.${i}`) : null);
  return (
    <section className={cx('rounded-lg border bg-bg-2/60 px-4 py-3 transition-colors duration-200', custom ? 'border-accent/40' : 'border-border-1')}>
      <div className="mb-1 flex items-center justify-between gap-2">
        <h3 className="flex items-center gap-2 text-sm font-semibold">
          <SlidersHorizontal size={14} className="text-fg-3" aria-hidden />
          {t('tasks.wizard.retention.editor')}
        </h3>
        {!custom && (
          <button type="button" onClick={onCustomize} className="text-xs font-medium text-info hover:underline">
            {t('tasks.wizard.retention.presets.custom')}
          </button>
        )}
      </div>
      <p className="mb-1 text-xs text-fg-3">{t('tasks.wizard.retention.editorHint')}</p>
      <RuleRow
        on={policy.keepLast !== undefined}
        onToggle={(on) => set({ keepLast: on ? 7 : undefined })}
        label={t('tasks.wizard.retention.rules.keepLast')}
        error={err('keepLast')}
      >
        <NumberField value={policy.keepLast ?? 7} min={1} max={10_000} onChange={(v) => set({ keepLast: v })} label={t('tasks.wizard.retention.rules.keepLast')} />
        <span className="w-12 text-xs text-fg-3">{t('tasks.wizard.retention.rules.keepLastUnit')}</span>
      </RuleRow>
      <RuleRow
        on={policy.keepWithinDays !== undefined}
        onToggle={(on) => set({ keepWithinDays: on ? 14 : undefined })}
        label={t('tasks.wizard.retention.rules.keepWithin')}
        error={err('keepWithin')}
      >
        <NumberField value={policy.keepWithinDays ?? 14} min={1} max={3650} onChange={(v) => set({ keepWithinDays: v })} label={t('tasks.wizard.retention.rules.keepWithin')} />
        <span className="w-12 text-xs text-fg-3">{t('tasks.wizard.retention.rules.keepWithinUnit')}</span>
      </RuleRow>
      <RuleRow
        on={gfs !== undefined}
        onToggle={(on) => set({ gfs: on ? { daily: 7, weekly: 4, monthly: 6, yearly: 1 } : undefined })}
        label={t('tasks.wizard.retention.rules.gfs')}
        error={err('gfs')}
        stacked
      >
        {(['daily', 'weekly', 'monthly', 'yearly'] as const).map((k) => (
          <label key={k} className="flex min-w-0 flex-col gap-1">
            <span className="truncate text-xs text-fg-3">{t(`tasks.wizard.retention.rules.${k}`)}</span>
            <NumberField
              value={gfs?.[k] ?? 0}
              min={0}
              max={1000}
              onChange={(v) => set({ gfs: { ...(gfs ?? { daily: 7, weekly: 4, monthly: 6, yearly: 1 }), [k]: v } })}
              label={t(`tasks.wizard.retention.rules.${k}`)}
              className="w-full justify-between [&_input]:w-8"
            />
          </label>
        ))}
      </RuleRow>
      <RuleRow
        on={policy.maxTotalBytes !== undefined}
        onToggle={(on) => set({ maxTotalBytes: on ? 20 * GB : undefined })}
        label={t('tasks.wizard.retention.rules.maxTotal')}
        error={err('maxTotal')}
      >
        <NumberField
          value={Math.round((policy.maxTotalBytes ?? 20 * GB) / GB)}
          min={1}
          max={100_000}
          onChange={(v) => set({ maxTotalBytes: v * GB })}
          label={t('tasks.wizard.retention.rules.maxTotal')}
        />
        <span className="w-12 text-xs text-fg-3">{t('tasks.wizard.retention.rules.maxTotalUnit')}</span>
      </RuleRow>
      <RuleRow on onToggle={() => undefined} label={t('tasks.wizard.retention.rules.minKeep')} error={err('minKeep')}>
        <NumberField value={policy.minKeep} min={1} max={1000} onChange={(v) => set({ minKeep: v })} label={t('tasks.wizard.retention.rules.minKeep')} />
        <span className="w-12 text-xs text-fg-3">{t('tasks.wizard.retention.rules.minKeepUnit')}</span>
      </RuleRow>
    </section>
  );
}

function Outcome({
  preview,
  policy,
  editing,
  locale,
  versionBytes,
}: {
  preview: RetentionPreviewDto | undefined;
  policy: RetentionPolicyDto;
  editing: boolean;
  locale: string;
  versionBytes: number | undefined;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const kept = preview?.keptCount ?? 0;
  const deleted = preview?.deletedCount ?? 0;
  const space = splitBytes(preview?.keptBytes ?? 0, locale);
  const max = policy.maxTotalBytes;
  const fill = max ? Math.min(1, (preview?.keptBytes ?? 0) / max) : 0;
  const total = Math.max(1, kept + deleted);
  return (
    <section className="flex flex-col gap-4 rounded-lg border border-border-1 bg-bg-2 p-4 shadow-node" aria-live="polite">
      <div className="grid grid-cols-2 gap-4">
        <div>
          <CountUp value={kept} format={(n) => formatNumber(Math.round(n), locale)} className="num text-[32px] leading-none font-semibold tracking-[-0.03em] text-ok" />
          <p className="mt-1 text-xs text-fg-2">{t('tasks.wizard.retention.keptLabel')}</p>
        </div>
        <div>
          <CountUp value={deleted} format={(n) => formatNumber(Math.round(n), locale)} className="num text-[32px] leading-none font-semibold tracking-[-0.03em] text-fg-3" />
          <p className="mt-1 text-xs text-fg-2">{t('tasks.wizard.retention.deletedLabel')}</p>
        </div>
      </div>
      {/* kept vs deleted proportion */}
      <div className="flex h-1.5 overflow-hidden rounded-full bg-hover" aria-hidden>
        <div
          className="motion-css h-full origin-left rounded-full bg-accent transition-transform duration-500"
          style={{ width: '100%', transform: `scaleX(${kept / total})` }}
        />
      </div>
      <div>
        <p className="text-xs text-fg-3">{t('tasks.wizard.retention.space')}</p>
        <p className="mt-1 flex items-baseline gap-1.5">
          <CountUp value={space.value} format={(n) => formatNumber(n, locale, space.digits === 0 ? 0 : 1)} className="num text-xl font-semibold text-fg-1" />
          <span className="text-sm text-fg-2">{space.unit}</span>
          {max !== undefined && <span className="text-sm text-fg-3">{t('tasks.wizard.retention.spaceOf', { max: formatBytes(max, locale) })}</span>}
        </p>
        {max !== undefined && (
          <div className="mt-2 h-2 overflow-hidden rounded-full bg-hover" aria-hidden>
            <div
              className="motion-css h-full origin-left rounded-full transition-[transform,background-color] duration-500"
              style={{ transform: `scaleX(${fill})`, background: preview?.quotaExceeded ? 'var(--line-warn)' : 'var(--accent)' }}
            />
          </div>
        )}
        {versionBytes !== undefined && <p className="mt-2 text-[11.5px] text-fg-3">{t('tasks.wizard.retention.perVersion', { size: formatBytes(versionBytes, locale) })}</p>}
      </div>
      <AnimatePresence initial={false}>
        {preview?.quotaExceeded && max !== undefined && (
          <motion.p
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
            className="flex items-start gap-2 rounded-sm border border-warn/30 bg-tint-warn px-3 py-2 text-xs leading-relaxed text-fg-1"
          >
            <TriangleAlert size={14} className="mt-px shrink-0 text-warn" aria-hidden />
            {t('tasks.wizard.retention.quotaExceeded', { max: formatBytes(max, locale), min: policy.minKeep })}
          </motion.p>
        )}
      </AnimatePresence>
      {editing && preview?.current && (
        <motion.p
          key={preview.current.deleteCount}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          transition={reduced ? reducedPreset : smooth}
          className={cx(
            'flex items-start gap-2 rounded-sm px-3 py-2 text-xs leading-relaxed',
            preview.current.deleteCount > 0 ? 'border border-err/30 bg-tint-err text-fg-1' : 'bg-hover text-fg-2',
          )}
        >
          <Info size={14} className={cx('mt-px shrink-0', preview.current.deleteCount > 0 ? 'text-err' : 'text-fg-3')} aria-hidden />
          {preview.current.deleteCount > 0
            ? t('tasks.wizard.retention.current', { count: preview.current.deleteCount, size: formatBytes(preview.current.freedBytes, locale) })
            : t('tasks.wizard.retention.currentNone')}
        </motion.p>
      )}
    </section>
  );
}
