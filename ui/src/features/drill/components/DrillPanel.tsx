/**
 * The restore drill of a version in its details (Registro, SDD §10.11): the last result with
 * what it checked and what did not match, the previous drills, and "Probar restauración"
 * with the phase and the progress of the drill while it runs (interpolated with
 * `progressSpring`; with reduced motion, a fade).
 */
import { FlaskConical, Square } from 'lucide-react';
import { motion, useSpring } from 'motion/react';
import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { ambient, progressSpring, reduced as reducedPreset } from '@/design-system/motion';
import { TONE_COLOR } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { VersionDto } from '@/lib/contracts';
import type { ActiveDrillDto } from '@/lib/contracts-drill';
import { errorText } from '@/lib/errors';
import { formatDateTime, formatDuration } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useCancelDrill, useDrillHistory, useDrillStatus, useStartDrill } from '@/lib/ipc-drill';
import { useToasts } from '@/shell/toasts';
import { activeDrillOf, checkedText, drillSentence, drillTone, phaseFraction, reasonText } from '../model/drill';
import { DrillBadge } from './DrillBadge';

export function DrillPanel({ version: v }: { version: VersionDto }) {
  const { t } = useTranslation('drill');
  const { t: tApp } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const status = useDrillStatus();
  const active = activeDrillOf(status.data, v.id);
  const start = useStartDrill();
  const cancel = useCancelDrill();
  const history = useDrillHistory({ versionId: v.id, pageSize: 6 });
  const toast = useToasts((s) => s.push);
  const failed = (e: unknown) => toast({ tone: 'err', text: t('action.failed', { message: errorText(tApp, e) }) });
  const last = history.data?.items[0];
  const older = history.data?.items.slice(1) ?? [];
  const canStart = v.status === 'available' && !active;
  return (
    <section className="flex min-w-0 flex-col gap-2 border-t border-border-1 pt-3" aria-labelledby={`drill-${v.id}`} data-testid="drill-panel">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 id={`drill-${v.id}`} className="flex items-center gap-1.5 text-xs font-semibold text-fg-1">
          <FlaskConical size={13} aria-hidden className="text-fg-3" />
          {t('panel.title')}
        </h4>
        {active ? (
          <Button
            size="sm"
            variant="ghost"
            icon={<Square size={12} aria-hidden />}
            disabled={cancel.isPending}
            onClick={() => cancel.mutate(active.drillId, { onSuccess: () => toast({ tone: 'neutral', text: t('action.cancelled') }), onError: failed })}
          >
            {t('action.cancel')}
          </Button>
        ) : (
          <Button
            size="sm"
            icon={<FlaskConical size={13} aria-hidden />}
            disabled={!canStart || start.isPending}
            onClick={() => start.mutate(v.id, { onSuccess: () => toast({ tone: 'info', text: t('action.started', { plan: v.planName }) }), onError: failed })}
            data-testid="drill-start"
          >
            {t('action.start')}
          </Button>
        )}
      </div>
      {active ? (
        <RunningDrill active={active} />
      ) : last ? (
        <div className="flex min-w-0 flex-col gap-1.5">
          <p className="text-xs" style={{ color: TONE_COLOR[drillTone(last)] }} data-testid="drill-result">
            {v.drill ? drillSentence(t, v.drill, now, locale) : <DrillBadge version={v} />}
          </p>
          <dl className="grid grid-cols-3 gap-x-6 gap-y-1 text-[11px]">
            <div>
              <dt className="text-fg-3">{t('panel.method')}</dt>
              <dd className="text-fg-1">{t(`method.${last.method}`)}</dd>
            </div>
            <div>
              <dt className="text-fg-3">{t('panel.last')}</dt>
              <dd className="num text-fg-1">
                {formatDateTime(last.finishedAt, locale)} · {t(`panel.trigger.${last.trigger}`)}
              </dd>
            </div>
            <div>
              <dt className="text-fg-3">{t('panel.duration')}</dt>
              <dd className="num text-fg-1">{formatDuration(last.durationMs, locale)}</dd>
            </div>
          </dl>
          {last.outcome !== 'skipped' && <p className="text-[11px] text-fg-3">{checkedText(t, last, locale)}</p>}
          {last.outcome === 'failed' && last.findings.length > 0 && (
            <div>
              <p className="text-[11px] text-fg-3">{t('panel.findings')}</p>
              <ul className="mt-0.5 list-disc pl-4 text-[11px] text-err">
                {last.findings.map((f) => (
                  <li key={f}>{f}</li>
                ))}
              </ul>
            </div>
          )}
          {last.outcome === 'skipped' && <p className="text-[11px] text-fg-2">{reasonText(t, last)}</p>}
          {older.length > 0 && (
            <div>
              <p className="text-[11px] text-fg-3">{t('panel.history')}</p>
              <ul className="mt-0.5 flex flex-col gap-0.5">
                {older.map((d) => (
                  <li key={d.id} className="num flex items-center gap-2 text-[11px]" style={{ color: TONE_COLOR[drillTone(d)] }}>
                    <span className="text-fg-2">{formatDateTime(d.finishedAt, locale)}</span>
                    <span>{t(`badge.${d.outcome}`)}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      ) : (
        <p className="text-[11px] text-fg-3">
          {t('panel.never')} {t('panel.hint')}
        </p>
      )}
    </section>
  );
}

function RunningDrill({ active }: { active: ActiveDrillDto }) {
  const { t } = useTranslation('drill');
  const { reduced } = useMotionPreference();
  const fraction = phaseFraction(active);
  const spring = useSpring(fraction ?? 0, progressSpring);
  useEffect(() => {
    spring.set(fraction ?? 0);
  }, [fraction, spring]);
  return (
    <div className="flex flex-col gap-1.5" data-testid="drill-running" aria-live="polite">
      <p className="text-xs text-info">
        {t('action.running')} · {t(`phase.${active.phase}`)}
      </p>
      <span className="h-1 w-full overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
        {fraction === undefined ? (
          <motion.span
            className="block h-full w-1/3 rounded-full bg-info"
            initial={{ opacity: 0.4 }}
            animate={{ opacity: reduced ? 0.7 : [0.4, 0.9, 0.4] }}
            transition={reduced ? reducedPreset : ambient}
          />
        ) : (
          <motion.span className="block h-full origin-left rounded-full bg-info" style={{ scaleX: reduced ? fraction : spring }} />
        )}
      </span>
    </div>
  );
}
