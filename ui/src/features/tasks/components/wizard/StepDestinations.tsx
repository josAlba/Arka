/**
 * Step 5 — where the versions are kept (SDD §14.4 "Destinos"): the primary (Este Mac by
 * default) and the copies, each with the task's retention or its own preset, and a warning
 * when every copy stays on this Mac. Each destination shows its measured speed tier and how
 * long a copy takes there; the best ones are marked as recommended (SDD §6.11.1: a
 * suggestion, it never changes anything) and a slow or unreliable primary is warned about.
 */
import { AlertTriangle, Check, Sparkles } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, Checkbox } from '@/design-system/primitives';
import type { PlanTargetDto, RetentionPolicyDto } from '@/lib/contracts';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { RETENTION_PRESETS, presetOf, type RetentionPresetId } from '@/lib/retention-format';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { AtRestLock, DestinationIcon } from '@/features/destinations/components/DestinationIcon';
import { SpeedTierIcon } from '@/features/destinations/components/SpeedTierIcon';
import { estimateText } from '@/features/destinations/model/speed';
import type { DestinationAdviceDto, DestinationEstimateDto } from '@/lib/contracts-destinations';
import { useDestinationAdvice } from '@/lib/ipc-destinations';
import { onlyThisMac, toggleCopy, withPrimary } from '@/features/destinations/model/destinations';
import type { WizardIssue } from '../../model/validation';
import { StepHeader } from './StepHeader';

type Choice = 'inherit' | Exclude<RetentionPresetId, 'custom'> | 'custom';

function choiceOf(retention: RetentionPolicyDto | undefined): Choice {
  if (!retention) return 'inherit';
  return presetOf(retention);
}

export function StepDestinations({
  targets,
  destinations,
  onChange,
  issues,
  planId,
  versionBytes,
}: {
  targets: PlanTargetDto[];
  destinations: DestinationDto[];
  onChange: (targets: PlanTargetDto[]) => void;
  issues: WizardIssue[];
  /** Editing: its last version gives the size of the next copy. */
  planId?: string;
  /** Creating: the estimated size of a version. */
  versionBytes?: number;
}) {
  const { t } = useTranslation('destinations');
  const advice = useDestinationAdvice(planId, versionBytes === undefined ? undefined : Math.round(versionBytes)).data;
  const { t: tr } = useTranslation();
  const primary = targets.find((x) => x.role === 'primary')?.destinationId;
  const others = destinations.filter((d) => d.id !== primary);
  const suggestedPrimary = advice?.recommendedPrimary;
  const suggestedPrimaryName = destinations.find((d) => d.id === suggestedPrimary)?.name;
  const applySuggestedPrimary = () => {
    if (suggestedPrimary) onChange(withPrimary(targets, suggestedPrimary));
  };
  const setRetention = (id: string, choice: Choice) =>
    onChange(
      targets.map((x) => {
        if (x.destinationId !== id) return x;
        if (choice === 'custom') return x;
        if (choice === 'inherit') return { destinationId: x.destinationId, role: x.role };
        return { ...x, retention: { ...RETENTION_PRESETS[choice] } };
      }),
    );

  const locale = useLocale();
  // A destination with a maximum space says what is left of it (SDD §6.11.3).
  const quotaLeft = (d: DestinationDto) =>
    d.quota
      ? ` · ${t('task.quotaLeft', { left: formatBytes(Math.max(0, d.quota.maxBytes - d.usedByArka), locale), max: formatBytes(d.quota.maxBytes, locale) })}`
      : '';
  const status = (d: DestinationDto) =>
    !d.mounted ? (
      <span className="text-xs text-warn">{t('task.disconnected')}</span>
    ) : (
      <span className={cx('text-xs', d.quotaExceeded ? 'text-err' : 'text-fg-3')}>
        {t(`status.${d.status}`)}
        {quotaLeft(d)}
      </span>
    );

  return (
    <div data-testid="step-destinations">
      <StepHeader title={t('task.stepTitle')} />
      <p className="-mt-2 mb-5 max-w-[70ch] text-sm text-fg-2">{t('task.stepSubtitle')}</p>
      <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] gap-6">
        <section aria-labelledby="dest-primary">
          <h3 id="dest-primary" className="mb-2 text-sm font-semibold">
            {t('task.primary')}
          </h3>
          <div className="flex flex-col gap-2" role="radiogroup" aria-labelledby="dest-primary">
            {destinations.map((d) => {
              const on = d.id === primary;
              return (
                <button
                  key={d.id}
                  type="button"
                  role="radio"
                  aria-checked={on}
                  onClick={() => onChange(withPrimary(targets, d.id))}
                  className={cx(
                    'flex items-center gap-3 rounded-md border px-3 py-2.5 text-left',
                    on ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
                  )}
                >
                  <DestinationIcon kind={d.kind} size={17} />
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1.5 truncate font-medium">
                      {d.name}
                      <AtRestLock encrypted={d.encrypted} label={t('card.encrypted')} />
                      <SpeedTierIcon speed={d.speed} withLabel focusable={false} />
                    </span>
                    {status(d)}
                    <Advice advice={advice} destinationId={d.id} primary />
                  </span>
                  {on && <Check size={16} className="text-info" aria-hidden />}
                </button>
              );
            })}
          </div>
          <PrimaryWarning
            advice={advice}
            destinationId={primary}
            {...(suggestedPrimary && suggestedPrimaryName && suggestedPrimary !== primary
              ? { suggestion: { name: suggestedPrimaryName, onApply: applySuggestedPrimary } }
              : {})}
          />
        </section>
        <section aria-labelledby="dest-copies">
          <h3 id="dest-copies" className="text-sm font-semibold">
            {t('task.copies')}
          </h3>
          <p className="mb-2 text-xs text-fg-3">{t('task.copiesHint')}</p>
          {others.length === 0 ? (
            <p className="text-sm text-fg-3">{t('task.noCopies')}</p>
          ) : (
            <ul className="flex flex-col gap-2">
              {others.map((d) => {
                const target = targets.find((x) => x.destinationId === d.id && x.role === 'copy');
                const choice = choiceOf(target?.retention);
                return (
                  <li key={d.id} className={cx('rounded-md border px-3 py-2.5', target ? 'border-border-2' : 'border-border-1')}>
                    <div className="flex items-center gap-3">
                      <Checkbox
                        checked={target !== undefined}
                        onChange={(on) => onChange(toggleCopy(targets, d.id, on))}
                        label={d.name}
                      />
                      <DestinationIcon kind={d.kind} size={16} />
                      <span className="min-w-0 truncate text-sm font-medium text-fg-1">{d.name}</span>
                      <AtRestLock encrypted={d.encrypted} label={t('card.encrypted')} />
                      <SpeedTierIcon speed={d.speed} withLabel />
                      <span className="ml-auto shrink-0">{status(d)}</span>
                    </div>
                    <div className="pl-7">
                      <Advice advice={advice} destinationId={d.id} />
                    </div>
                    {target && (
                      <label className="mt-2 flex items-center gap-2 pl-7 text-xs text-fg-2">
                        {t('task.retention')}
                        <select
                          className="rounded-md border border-border-1 bg-bg-1 px-2 py-1 text-xs text-fg-1"
                          value={choice}
                          aria-label={`${t('task.retention')} · ${d.name}`}
                          onChange={(e) => setRetention(d.id, e.target.value as Choice)} // the option values are Choice
                        >
                          <option value="inherit">{t('task.inherit')}</option>
                          {(['basic', 'recommended', 'limited', 'all'] as const).map((p) => (
                            <option key={p} value={p}>
                              {t(`task.presets.${p}`)}
                            </option>
                          ))}
                          {choice === 'custom' && <option value="custom">{t('task.presets.custom')}</option>}
                        </select>
                      </label>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
          {onlyThisMac(targets, destinations) && (
            <p role="note" className="mt-4 flex items-start gap-2 rounded-md border border-warn/40 bg-[var(--tint-warn)] px-3 py-2 text-sm text-fg-1" data-testid="only-this-mac">
              <AlertTriangle size={16} className="mt-0.5 shrink-0 text-warn" aria-hidden />
              {t('task.onlyThisMac')}
            </p>
          )}
          {issues[0] && <p className="mt-3 text-sm text-err">{tr(`tasks.wizard.issues.${issues[0]}`)}</p>}
        </section>
      </div>
    </div>
  );
}

/** "~4 min por copia aquí" and the recommendation of one destination. */
function Advice({ advice, destinationId, primary = false }: { advice: DestinationAdviceDto | undefined; destinationId: string; primary?: boolean }) {
  const { t } = useTranslation('destinations');
  const estimate = advice?.destinations.find((e) => e.destinationId === destinationId);
  if (!advice || !estimate) return null;
  const recommended = primary ? advice.recommendedPrimary === destinationId : advice.recommendedOffsite === destinationId;
  const time = estimate.copySeconds !== undefined ? estimateText(t, estimate.copySeconds, estimate.approximate) : undefined;
  if (!time && !recommended) return null;
  return (
    <span className="mt-0.5 flex flex-wrap items-center gap-x-2 text-xs text-fg-2" data-testid={`advice-${destinationId}`}>
      {time && <span className="tnum">{t('speed.perCopy', { time })}</span>}
      {recommended && (
        <span className="inline-flex items-center gap-1 text-info" data-testid={primary ? 'recommended-primary' : 'recommended-offsite'}>
          <Sparkles size={11} aria-hidden />
          {t(primary ? 'speed.recommendedPrimary' : 'speed.recommendedOffsite')}
        </span>
      )}
    </span>
  );
}

/** A slow or unreliable primary: "mejor como copia" (never changes anything by itself). */
function PrimaryWarning({
  advice,
  destinationId,
  suggestion,
}: {
  advice: DestinationAdviceDto | undefined;
  destinationId: string | undefined;
  suggestion?: { name: string; onApply: () => void };
}) {
  const { t } = useTranslation('destinations');
  const e: DestinationEstimateDto | undefined = advice?.destinations.find((x) => x.destinationId === destinationId);
  if (!e || (!e.slowPrimary && !e.unreliablePrimary)) return null;
  const time = e.copySeconds !== undefined ? estimateText(t, e.copySeconds, e.approximate) : '';
  const text = e.slowPrimary && e.unreliablePrimary ? t('speed.warnBoth', { time }) : e.slowPrimary ? t('speed.warnSlow', { time }) : t('speed.warnUnreliable');
  return (
    <div role="note" className="mt-3 flex flex-col items-start gap-2 rounded-md border border-warn/40 bg-[var(--tint-warn)] px-3 py-2 text-sm text-fg-1" data-testid="primary-warning">
      <span className="flex items-start gap-2">
        <AlertTriangle size={16} className="mt-0.5 shrink-0 text-warn" aria-hidden />
        {text}
      </span>
      {suggestion && (
        <Button size="sm" variant="secondary" onClick={suggestion.onApply} data-testid="primary-warning-apply">
          {t('task.useAsPrimary', { name: suggestion.name })}
        </Button>
      )}
    </div>
  );
}
