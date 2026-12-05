/** Step 5 — name, compression (speed ↔ size, with live estimate), method, timeout, retries. */
import { Power, RotateCcw, Timer } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Field, NumberField, Segmented, Slider, Switch, TextInput } from '@/design-system/primitives';
import type { AccessKind, ResourceKind } from '@/lib/contracts';
import { TaskConditions } from '@/features/daily/components/ConditionsEditor';
import { HooksEditor } from '@/features/daily/components/HooksEditor';
import { formatBytes, formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import type { DraftAction } from '../../hooks/useWizardDraft';
import type { WizardDraft } from '../../model/draft';
import { estimateDurationS, estimateStoredBytes, suggestedTimeoutMinutes } from '../../model/estimate';
import type { WizardIssue } from '../../model/validation';
import { StepHeader } from './StepHeader';
import { ModePicker } from '@/features/incremental/components/ModePicker';
import { supportsIncremental, type VersionFormat } from '@/features/incremental/model';

export function StepOptions({
  draft,
  dispatch,
  issues,
  sourceBytes,
  sourceFiles,
  originalFormat,
  accesses = [],
}: {
  draft: WizardDraft;
  dispatch: (a: DraftAction) => void;
  issues: WizardIssue[];
  sourceBytes: number | undefined;
  /** Files of the selection preview (the incremental mode is recommended over 10 000). */
  sourceFiles?: number | undefined;
  /** Editing: the backup mode the task has now. */
  originalFormat?: VersionFormat;
  /** Accesses of the server: scripts need SFTP or local (SDD §10.12). */
  accesses?: AccessKind[];
}) {
  const { t } = useTranslation();
  const locale = useLocale();
  const o = draft.options;
  const err = (i: WizardIssue) => (issues.includes(i) ? t(`tasks.wizard.issues.${i}`) : null);
  const modes = supportsIncremental(draft.kind);
  const incremental = modes && o.format === 'dedup';
  const estimatedSeconds = sourceBytes === undefined ? undefined : estimateDurationS(sourceBytes, o);
  const suggestedTimeout = suggestedTimeoutMinutes(estimatedSeconds);
  const timeoutHint =
    estimatedSeconds === undefined
      ? t('tasks.wizard.options.timeoutHint')
      : t('tasks.wizard.options.timeoutHintEstimate', { estimate: formatDuration(estimatedSeconds * 1000, locale), max: o.timeoutMinutes });
  return (
    <div>
      <StepHeader title={t('tasks.wizard.options.title')} />
      <div className="grid grid-cols-[minmax(0,1.2fr)_minmax(0,1fr)] gap-6">
        <div className="flex flex-col gap-5">
          <Field label={t('tasks.wizard.options.name')} hint={t('tasks.wizard.options.nameHint')} error={err('nameRequired') ?? err('nameTaken')}>
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={draft.name}
                onChange={(e) => dispatch({ type: 'name', name: e.target.value })}
                className="h-9 text-md"
              />
            )}
          </Field>
          {modes && (
            <ModePicker
              options={o}
              onChange={(options) => dispatch({ type: 'options', options })}
              sourceBytes={sourceBytes}
              sourceFiles={sourceFiles}
              {...(originalFormat ? { original: originalFormat } : {})}
            />
          )}
          {incremental ? (
            <IncrementalCompressionNote />
          ) : (
            <section className="rounded-lg border border-border-1 bg-bg-2/60 p-5">
              <div className="flex items-baseline justify-between">
                <h3 className="text-sm font-semibold">{t('tasks.wizard.options.compression')}</h3>
                <span className="num text-sm text-ok">{t('tasks.wizard.options.compressionValue', { level: o.compressionLevel })}</span>
              </div>
              <Slider
                className="mt-3"
                value={o.compressionLevel}
                min={0}
                max={9}
                onChange={(v) => dispatch({ type: 'options', options: { compressionLevel: v } })}
                label={t('tasks.wizard.options.compression')}
                valueText={t('tasks.wizard.options.compressionValue', { level: o.compressionLevel })}
                startLabel={t('tasks.wizard.options.faster')}
                endLabel={t('tasks.wizard.options.smaller')}
              />
              <Estimate kind={draft.kind} level={o.compressionLevel} method={o.method} sourceBytes={sourceBytes} />
              <div className="mt-5 flex items-center justify-between gap-4">
                <div>
                  <p className="text-sm text-fg-1">{t('tasks.wizard.options.method')}</p>
                  <p className="mt-0.5 max-w-[40ch] text-xs text-fg-3">{t('tasks.wizard.options.methodHint')}</p>
                </div>
                <Segmented
                  label={t('tasks.wizard.options.method')}
                  value={o.method}
                  onChange={(method) => dispatch({ type: 'options', options: { method } })}
                  options={[
                    { value: 'deflate', label: t('tasks.wizard.options.deflate') },
                    { value: 'zstd', label: t('tasks.wizard.options.zstd') },
                  ]}
                />
              </div>
            </section>
          )}
        </div>
        <div className="flex flex-col gap-3">
          <OptionRow icon={<Timer size={16} />} title={t('tasks.wizard.options.timeout')} hint={timeoutHint} error={err('timeout')}>
            <div className="flex flex-col items-end gap-1">
              <NumberField
                value={o.timeoutMinutes}
                min={1}
                max={1440}
                step={5}
                suffix={t('tasks.wizard.options.timeoutUnit')}
                onChange={(v) => dispatch({ type: 'options', options: { timeoutMinutes: v } })}
                label={t('tasks.wizard.options.timeout')}
              />
              {suggestedTimeout !== o.timeoutMinutes && (
                <Button size="sm" variant="ghost" onClick={() => dispatch({ type: 'options', options: { timeoutMinutes: suggestedTimeout } })}>
                  {t('tasks.wizard.options.useSuggestedTimeout', { minutes: suggestedTimeout })}
                </Button>
              )}
            </div>
          </OptionRow>
          <OptionRow icon={<RotateCcw size={16} />} title={t('tasks.wizard.options.retries')} hint={t('tasks.wizard.options.retriesHint')} error={err('retries')}>
            <NumberField value={o.retries} min={0} max={5} onChange={(v) => dispatch({ type: 'options', options: { retries: v } })} label={t('tasks.wizard.options.retries')} />
          </OptionRow>
          <OptionRow icon={<Power size={16} />} title={t('tasks.wizard.options.enabled')} hint={t('tasks.wizard.options.enabledHint')}>
            <Switch checked={draft.enabled} onCheckedChange={(v) => dispatch({ type: 'enabled', enabled: v })} label={t('tasks.wizard.options.enabled')} />
          </OptionRow>
        </div>
      </div>
      <div className="mt-6 flex flex-col gap-4">
        <HooksEditor
          value={o.hooks ?? {}}
          onChange={(hooks) => dispatch({ type: 'hooks', hooks })}
          serverId={draft.serverId}
          noAccess={draft.serverId !== null && !accesses.some((a) => a === 'sftp' || a === 'local')}
          planName={draft.name}
        />
        <TaskConditions value={o.conditions} onChange={(conditions) => dispatch({ type: 'conditions', conditions })} />
      </div>
    </div>
  );
}

/** With the incremental mode the zip compression is not used (zstd per chunk, ADR-013). */
function IncrementalCompressionNote() {
  const { t } = useTranslation('incremental');
  return (
    <p className="rounded-md border border-border-1 px-4 py-3 text-xs leading-snug text-fg-3" data-testid="mode-no-compression">
      {t('mode.noCompression')}
    </p>
  );
}

function OptionRow({
  icon,
  title,
  hint,
  error,
  children,
  muted,
}: {
  icon: React.ReactNode;
  title: string;
  hint: string;
  error?: string | null;
  children: React.ReactNode;
  muted?: boolean;
}) {
  return (
    <div className={muted ? 'rounded-md border border-border-1 p-4 opacity-60' : 'rounded-md border border-border-1 bg-bg-2/60 p-4'}>
      <div className="flex items-center gap-3">
        <span className="grid size-8 shrink-0 place-items-center rounded-md bg-hover text-fg-2 [&_svg]:block" aria-hidden>
          {icon}
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium text-fg-1">{title}</p>
          <p className="mt-0.5 text-xs leading-snug text-fg-3">{hint}</p>
        </div>
        {children}
      </div>
      {error && <p className="mt-2 text-xs text-err">{error}</p>}
    </div>
  );
}

/** Two bars that move with the slider: how big and how long, relative to level 0 / level 9. */
function Estimate({ kind, level, method, sourceBytes }: { kind: ResourceKind; level: number; method: 'deflate' | 'zstd'; sourceBytes: number | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const src = sourceBytes ?? 1e9;
  const size = estimateStoredBytes(kind, src, { compressionLevel: level, method });
  const time = estimateDurationS(src, { compressionLevel: level, method });
  const maxSize = estimateStoredBytes(kind, src, { compressionLevel: 0, method: 'deflate' });
  const maxTime = estimateDurationS(src, { compressionLevel: 9, method: 'deflate' });
  const rows = [
    { label: t('tasks.wizard.options.estSize'), value: formatBytes(size, locale), f: size / maxSize, color: 'var(--accent)' },
    { label: t('tasks.wizard.options.estTime'), value: formatDuration(time * 1000, locale), f: time / maxTime, color: 'var(--info)' },
  ];
  return (
    <dl className="mt-4 flex flex-col gap-2.5" aria-live="polite">
      {rows.map((r) => (
        <div key={r.label} className="grid grid-cols-[120px_1fr_88px] items-center gap-3">
          <dt className="text-xs text-fg-3">{r.label}</dt>
          <div className="h-2 overflow-hidden rounded-full bg-hover" aria-hidden>
            <div className="motion-css h-full origin-left rounded-full transition-transform duration-300" style={{ transform: `scaleX(${Math.min(1, r.f)})`, background: r.color }} />
          </div>
          <dd className="num text-right text-sm text-fg-1">{r.value}</dd>
        </div>
      ))}
    </dl>
  );
}
