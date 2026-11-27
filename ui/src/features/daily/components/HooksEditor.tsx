/**
 * Scripts before and after a copy (SDD §10.12): program and arguments apart, time limit,
 * what happens if it fails, and "Probar" on the server. The backend refuses arguments that
 * look like secrets; the editor warns about shells.
 */
import { FlaskConical, Minus, Plus, ScrollText, Terminal, TriangleAlert, X } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, IconButton, NumberField, Segmented, TextInput } from '@/design-system/primitives';
import type { HookInput, HookStage, HooksInput, HookTestDto } from '@/lib/contracts-daily';
import { errorText } from '@/lib/errors';
import { formatDuration } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useTestHook } from '@/lib/ipc-daily';
import { hookWarnings, newHook } from '../model/hooks';

export interface HooksEditorProps {
  value: HooksInput;
  onChange: (hooks: HooksInput) => void;
  /** The server the scripts run on (`null`: not chosen yet, "Probar" disabled). */
  serverId: string | null;
  /** The server cannot run commands (no SFTP / local access). */
  noAccess?: boolean;
  /** `{plan}` of "Probar". */
  planName?: string;
}

export function HooksEditor({ value, onChange, serverId, noAccess, planName }: HooksEditorProps) {
  const { t } = useTranslation('daily');
  return (
    <section className="rounded-lg border border-border-1 bg-bg-2/60 p-5" aria-labelledby="hooks-title">
      <div className="flex items-start gap-3">
        <span className="grid size-8 shrink-0 place-items-center rounded-md bg-hover text-fg-2" aria-hidden>
          <ScrollText size={16} />
        </span>
        <div className="min-w-0 flex-1">
          <h3 id="hooks-title" className="text-sm font-semibold text-fg-1">
            {t('hooks.title')}
          </h3>
          <p className="mt-0.5 text-xs leading-snug text-fg-3">{t('hooks.hint')}</p>
        </div>
      </div>
      {noAccess && (
        <p className="mt-3 flex items-center gap-2 text-xs text-warn">
          <TriangleAlert size={14} aria-hidden />
          {t('hooks.noAccess')}
        </p>
      )}
      <div className="mt-4 grid grid-cols-2 gap-4">
        {(['before', 'after'] as const).map((stage) => (
          <HookSlot
            key={stage}
            stage={stage}
            hook={value[stage]}
            onChange={(hook) => {
              const next = { ...value };
              if (hook) next[stage] = hook;
              else delete next[stage];
              onChange(next);
            }}
            serverId={noAccess ? null : serverId}
            {...(planName !== undefined ? { planName } : {})}
          />
        ))}
      </div>
      <p className="mt-3 font-mono text-[11px] text-fg-3">{t('hooks.variables')}</p>
    </section>
  );
}

function HookSlot({
  stage,
  hook,
  onChange,
  serverId,
  planName,
}: {
  stage: HookStage;
  hook: HookInput | undefined;
  onChange: (hook: HookInput | undefined) => void;
  serverId: string | null;
  planName?: string;
}) {
  const { t } = useTranslation('daily');
  const { t: tt } = useTranslation();
  const test = useTestHook();
  const [result, setResult] = useState<HookTestDto | null>(null);
  const label = t(stage === 'before' ? 'hooks.before' : 'hooks.after');
  if (!hook) {
    return (
      <div className="flex min-h-[148px] flex-col items-start justify-center gap-2 rounded-md border border-dashed border-border-2 p-4">
        <p className="text-sm font-medium text-fg-1">{label}</p>
        <Button size="sm" icon={<Plus size={14} aria-hidden />} onClick={() => onChange(newHook())} aria-label={`${t('hooks.add')} · ${label}`}>
          {t('hooks.add')}
        </Button>
      </div>
    );
  }
  const warnings = hookWarnings(hook);
  const set = (patch: Partial<HookInput>) => {
    setResult(null);
    onChange({ ...hook, ...patch });
  };
  return (
    <div className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-1 p-4" data-testid={`hook-${stage}`}>
      <div className="flex items-center justify-between">
        <p className="text-sm font-medium text-fg-1">{label}</p>
        <IconButton label={`${t('hooks.remove')} · ${label}`} onClick={() => onChange(undefined)} icon={<X size={14} />} />
      </div>
      <label className="flex flex-col gap-1 text-xs text-fg-2">
        {t('hooks.program')}
        <TextInput
          mono
          value={hook.program}
          placeholder={t('hooks.programPlaceholder')}
          onChange={(e) => set({ program: e.target.value })}
          leading={<Terminal size={13} />}
          aria-label={`${t('hooks.program')} · ${label}`}
        />
      </label>
      <div className="flex flex-col gap-1.5">
        <span className="text-xs text-fg-2">{t('hooks.args')}</span>
        {hook.args.map((arg, i) => (
          <div key={i} className="flex items-center gap-1.5">
            <TextInput
              mono
              className="flex-1"
              value={arg}
              placeholder={t('hooks.argPlaceholder')}
              onChange={(e) => set({ args: hook.args.map((a, j) => (j === i ? e.target.value : a)) })}
              aria-label={`${t('hooks.args')} ${i + 1} · ${label}`}
            />
            <IconButton label={t('hooks.removeArg', { n: i + 1 })} onClick={() => set({ args: hook.args.filter((_, j) => j !== i) })} icon={<Minus size={14} />} />
          </div>
        ))}
        <Button size="sm" variant="ghost" icon={<Plus size={13} aria-hidden />} onClick={() => set({ args: [...hook.args, ''] })} className="self-start">
          {t('hooks.addArg')}
        </Button>
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <label className="flex flex-col gap-1 text-xs text-fg-2">
          {t('hooks.timeout')}
          <NumberField
            value={hook.timeoutSecs ?? 60}
            min={1}
            max={600}
            step={5}
            suffix={t('hooks.timeoutUnit')}
            onChange={(v) => set({ timeoutSecs: v })}
            label={`${t('hooks.timeout')} · ${label}`}
          />
        </label>
        <div className="flex flex-col gap-1 text-xs text-fg-2">
          {t('hooks.onFailure')}
          <Segmented
            size="sm"
            label={`${t('hooks.onFailure')} · ${label}`}
            value={hook.onFailure}
            onChange={(onFailure) => set({ onFailure })}
            options={[
              { value: 'abortRun', label: t('hooks.abortRun') },
              { value: 'warnAndContinue', label: t('hooks.warnAndContinue') },
            ]}
          />
        </div>
      </div>
      {stage === 'after' && <p className="text-[11px] text-fg-3">{t('hooks.afterFailureNote')}</p>}
      {warnings.map((w) => (
        <p key={w} className="flex items-start gap-1.5 text-xs text-warn" role="note">
          <TriangleAlert size={13} className="mt-0.5 shrink-0" aria-hidden />
          {t(w === 'shell' ? 'hooks.shellWarning' : 'hooks.secretWarning')}
        </p>
      ))}
      <div className="flex items-center gap-2">
        <Button
          size="sm"
          icon={<FlaskConical size={13} aria-hidden />}
          disabled={!serverId || hook.program.trim() === '' || test.isPending}
          onClick={() => {
            if (!serverId) return;
            setResult(null);
            test.mutate(
              { serverId, stage, hook, ...(planName ? { planName } : {}) },
              { onSuccess: setResult },
            );
          }}
        >
          {test.isPending ? t('hooks.testing') : t('hooks.test')}
        </Button>
        {test.isError && <span className="text-xs text-err">{errorText(tt, test.error)}</span>}
      </div>
      {result && <TestResult result={result} />}
    </div>
  );
}

function TestResult({ result }: { result: HookTestDto }) {
  const { t } = useTranslation('daily');
  const locale = useLocale();
  const duration = formatDuration(result.durationMs, locale);
  const headline = result.timedOut
    ? t('hooks.testTimedOut')
    : result.error
      ? t('hooks.testError', { error: result.error })
      : result.ok
        ? t('hooks.testOk', { duration })
        : t('hooks.testFailed', { code: result.exitCode ?? '?', duration });
  return (
    <div className="rounded-md border border-border-1 bg-bg-0" role="status" aria-live="polite" data-testid="hook-test-result">
      <p className={result.ok ? 'px-3 pt-2 text-xs font-medium text-ok' : 'px-3 pt-2 text-xs font-medium text-err'}>
        {result.ok ? '✓ ' : '✕ '}
        {headline}
      </p>
      <pre className="max-h-40 overflow-auto px-3 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-fg-2">
        {result.output || t('hooks.noOutput')}
      </pre>
      {result.truncated && <p className="px-3 pb-2 text-[11px] text-fg-3">{t('hooks.truncated')}</p>}
    </div>
  );
}
