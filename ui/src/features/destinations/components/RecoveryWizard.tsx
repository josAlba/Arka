/**
 * "Recuperar Arka desde mis copias" (SDD §16.2): Dónde están (the volumes that hold a
 * repository of Arka and the destinations already known) → Contraseña (when the copies are
 * encrypted: the password or the recovery key) → Qué se recupera (the configuration snapshot
 * of the destination and its catalog) → import (tasks paused) + rebuild of the registry →
 * "Reanudar todo".
 */
import { AlertTriangle, CheckCircle2, HardDrive, Lock, RefreshCw } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useId, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Badge, Button, Dialog, Switch, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useStepTitleFocus } from '@/design-system/useStepTitleFocus';
import type { RecoverySourceDto } from '@/lib/contracts-destinations';
import type { ImportPreviewDto, ImportResultDto, RebuildResultDto } from '@/lib/contracts-ops';
import { errorCode, errorText, lockedDestination } from '@/lib/errors';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { getBackend, usePlans, useSetPlanEnabled } from '@/lib/ipc';
import { useOpenRecoverySource, useRecoverySources } from '@/lib/ipc-destinations';
import { useImportConfig, usePreviewImport, useRebuildCatalog } from '@/lib/ipc-ops';
import { useToasts } from '@/shell/toasts';
import { useDestinationsUi } from '../store';
import { DestinationIcon } from './DestinationIcon';
import { FormField } from './FormField';
import { LockGlyph } from './LockGlyph';

type Step = 'source' | 'unlock' | 'preview' | 'done';
const STEPS: Step[] = ['source', 'unlock', 'preview', 'done'];

interface Snapshot {
  destinationId: string;
  xml?: string;
  secretsPassword?: string;
  versions: number;
  lastCopyAt?: string;
  encrypted: boolean;
  /** The sealed snapshot has no MAC (an older Arka wrote it): nothing proves it is ours. */
  unauthenticated: boolean;
  preview?: ImportPreviewDto;
}

export function RecoveryWizard() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const open = useDestinationsUi((s) => s.recoveryOpen);
  const setOpen = useDestinationsUi((s) => s.openRecovery);
  const sources = useRecoverySources(open);
  const openSource = useOpenRecoverySource();
  const previewImport = usePreviewImport();
  const importConfig = useImportConfig();
  const rebuild = useRebuildCatalog();
  const plans = usePlans();
  const setEnabled = useSetPlanEnabled();
  const toast = useToasts((s) => s.push);
  const [step, setStep] = useState<Step>('source');
  const [chosen, setChosen] = useState<RecoverySourceDto | null>(null);
  const [useRecovery, setUseRecovery] = useState(false);
  const [secret, setSecret] = useState('');
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ imported?: ImportResultDto; rebuilt: RebuildResultDto } | null>(null);
  const [seenOpen, setSeenOpen] = useState(open);
  if (seenOpen !== open) {
    setSeenOpen(open);
    if (open) {
      setStep('source');
      setChosen(null);
      setSecret('');
      setUseRecovery(false);
      setRemember(false);
      setError(null);
      setSnapshot(null);
      setResult(null);
    }
  }
  const fail = (e: unknown) => setError(errorText(tr, e));

  /** Reads the snapshot of the opened destination and previews its import. */
  const readSnapshot = async (destinationId: string) => {
    const snap = await getBackend().getRecoverySnapshot(destinationId);
    const out: Snapshot = { ...snap };
    if (snap.xml) out.preview = await previewImport.mutateAsync({ xml: snap.xml, password: snap.secretsPassword ?? null });
    setSnapshot(out);
    setStep('preview');
  };

  const openChosen = async (withCredential: boolean) => {
    if (!chosen) return;
    setBusy(true);
    setError(null);
    try {
      const source = chosen.volumeUuid ? { volumeUuid: chosen.volumeUuid, root: chosen.root ?? '', kind: chosen.kind } : { destinationId: chosen.destinationId ?? '' };
      const credential = withCredential ? (useRecovery ? { recoveryKey: secret } : { password: secret }) : undefined;
      const id = await openSource.mutateAsync({ source, ...(credential ? { credential } : {}), remember: !useRecovery && remember });
      await readSnapshot(id);
    } catch (e) {
      if (lockedDestination(e)) setStep('unlock');
      else {
        const code = errorCode(e);
        setError(code === 'wrong_password' ? t('unlock.wrong') : code === 'invalid_recovery_key' ? t('unlock.invalidKey') : errorText(tr, e));
      }
    } finally {
      setBusy(false);
    }
  };

  const recover = async () => {
    if (!snapshot) return;
    setBusy(true);
    setError(null);
    try {
      const imported = snapshot.xml
        ? await importConfig.mutateAsync({ xml: snapshot.xml, password: snapshot.secretsPassword ?? null, decisions: [], defaultAction: 'copy' })
        : undefined;
      const rebuilt = await rebuild.mutateAsync();
      setResult({ ...(imported ? { imported } : {}), rebuilt });
      setStep('done');
    } catch (e) {
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  const resumeAll = async () => {
    const paused = (await plans.refetch()).data?.filter((p) => !p.enabled) ?? [];
    try {
      for (const p of paused) await setEnabled.mutateAsync({ planId: p.id, enabled: true });
      toast({ tone: 'ok', text: t('recovery.resumed') });
      setOpen(false);
    } catch (e) {
      fail(e);
    }
  };

  const counts = snapshot?.preview
    ? {
        groups: snapshot.preview.items.filter((i) => i.kind === 'group').length,
        servers: snapshot.preview.items.filter((i) => i.kind === 'server').length,
        tasks: snapshot.preview.items.filter((i) => i.kind === 'task').length,
        destinations: snapshot.preview.items.filter((i) => i.kind === 'destination').length,
      }
    : null;
  const index = STEPS.indexOf(step);
  const formId = useId();
  const stepTitle = t(`recovery.steps.${step}`);
  const submitStep = () => {
    if (busy) return;
    if (step === 'source') {
      if (chosen) void openChosen(false);
    } else if (step === 'unlock') {
      if (secret.trim()) void openChosen(true);
    } else if (step === 'preview') {
      if (snapshot) void recover();
    } else {
      void resumeAll();
    }
  };

  const footer = (
    <div className="flex w-full items-center gap-2">
      {error && (
        <p role="alert" className="text-sm text-err">
          {error}
        </p>
      )}
      <div className="ml-auto flex gap-2">
        {step === 'source' && (
          <Button variant="primary" type="submit" form={formId} disabled={!chosen || busy} data-testid="recovery-open">
            {t('recovery.open')}
          </Button>
        )}
        {step === 'unlock' && (
          <Button variant="primary" type="submit" form={formId} disabled={!secret.trim() || busy} data-testid="recovery-unlock">
            {t('unlock.submit')}
          </Button>
        )}
        {step === 'preview' && (
          <Button variant="primary" type="submit" form={formId} disabled={busy} data-testid="recovery-recover">
            {t('recovery.recover')}
          </Button>
        )}
        {step === 'done' && (
          <>
            <Button onClick={() => setOpen(false)}>{t('recovery.close')}</Button>
            <Button variant="primary" type="submit" form={formId} data-testid="recovery-resume">
              {t('recovery.resumeAll')}
            </Button>
          </>
        )}
      </div>
    </div>
  );

  return (
    <Dialog open={open} onOpenChange={setOpen} title={t('recovery.title')} description={t(`recovery.steps.${step}`)} size="lg" modalLock footer={footer}>
      <form
        noValidate
        id={formId}
        data-testid="recovery-wizard"
        data-step={step}
        onSubmit={(e) => {
          e.preventDefault();
          submitStep();
        }}
      >
        <p className="sr-only" aria-live="polite">
          {t('wizard.stepAnnounce', { n: index + 1, total: STEPS.length, title: stepTitle })}
        </p>
        <ol className="mb-5 flex gap-2" aria-label={t('recovery.title')}>
          {STEPS.map((s, i) => (
            <li
              key={s}
              aria-current={s === step ? 'step' : undefined}
              className={cx(
                'flex items-center gap-2 rounded-full border px-3 py-1 text-xs',
                s === step ? 'border-info text-fg-1' : i < index ? 'border-border-2 text-fg-2' : 'border-border-1 text-fg-3',
              )}
            >
              <span className="num">{i + 1}</span>
              {t(`recovery.steps.${s}`)}
            </li>
          ))}
        </ol>
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={step}
            initial={{ opacity: 0, x: reduced ? 0 : 24 }}
            animate={{ opacity: 1, x: 0 }}
            exit={{ opacity: 0, x: reduced ? 0 : -24 }}
            transition={reduced ? reducedPreset : smooth}
            className="min-h-[260px]"
          >
            {step === 'source' && (
              <div className="flex flex-col gap-3">
                <div className="flex items-center justify-between">
                  <StepHeading className="font-semibold">{t('recovery.sourcesTitle')}</StepHeading>
                  <Button size="sm" variant="ghost" icon={<RefreshCw size={13} aria-hidden />} onClick={() => void sources.refetch()}>
                    {t('recovery.rescan')}
                  </Button>
                </div>
                {sources.data && sources.data.length === 0 && <p className="text-sm text-fg-3">{t('recovery.sourcesEmpty')}</p>}
                <div className="flex flex-col gap-2" role="radiogroup" aria-label={t('recovery.sourcesTitle')}>
                  {(sources.data ?? []).map((s) => (
                    <button
                      key={s.key}
                      type="button"
                      role="radio"
                      aria-checked={chosen?.key === s.key}
                      disabled={!s.connected}
                      onClick={() => setChosen(s)}
                      data-testid={`recovery-source-${s.key}`}
                      className={cx(
                        'flex items-center gap-3 rounded-md border p-3 text-left disabled:opacity-50',
                        chosen?.key === s.key ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
                      )}
                    >
                      <DestinationIcon kind={s.kind} size={18} />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate font-medium text-fg-1">{s.name}</span>
                        <span className="block truncate font-mono text-xs text-fg-3">{s.path}</span>
                      </span>
                      {s.encrypted && (
                        <Badge tone="info" icon={<Lock size={11} aria-hidden />}>
                          {t('recovery.encrypted')}
                        </Badge>
                      )}
                      {s.hasConfig && <Badge tone="neutral">{t('recovery.hasConfig')}</Badge>}
                      {!s.connected && <Badge tone="neutral">{t('recovery.disconnected')}</Badge>}
                    </button>
                  ))}
                </div>
                <p className="flex items-center gap-2 text-xs text-fg-3">
                  <HardDrive size={13} aria-hidden />
                  {t('recovery.serverHint')}
                </p>
              </div>
            )}
            {step === 'unlock' && (
              <div className="flex max-w-[56ch] flex-col gap-4" data-testid="recovery-unlock-step">
                <div className="flex items-center gap-3">
                  <LockGlyph open={false} />
                  <div>
                    <StepHeading className="font-semibold">{t('recovery.unlockTitle')}</StepHeading>
                    <p className="text-sm text-fg-2">{t('recovery.unlockBody')}</p>
                  </div>
                </div>
                <FormField label={useRecovery ? t('unlock.recoveryKey') : t('unlock.password')}>
                  <TextInput
                    type={useRecovery ? 'text' : 'password'}
                    mono={useRecovery}
                    value={secret}
                    onChange={(e) => setSecret(e.target.value)}
                    autoComplete="off"
                    data-testid="recovery-secret"
                  />
                </FormField>
                <button type="button" className="self-start text-xs text-info underline-offset-2 hover:underline" onClick={() => setUseRecovery((r) => !r)}>
                  {useRecovery ? t('unlock.usePassword') : t('unlock.useRecovery')}
                </button>
                {!useRecovery && (
                  <label className="flex items-center gap-3 text-sm">
                    <Switch checked={remember} onCheckedChange={setRemember} label={t('unlock.remember')} />
                    {t('unlock.remember')}
                  </label>
                )}
              </div>
            )}
            {step === 'preview' && snapshot && (
              <div className="flex flex-col gap-4" data-testid="recovery-preview">
                <StepHeading className="font-semibold">{t('recovery.previewTitle')}</StepHeading>
                {counts ? (
                  <ul className="grid grid-cols-5 gap-3">
                    {(
                      [
                        ['groups', counts.groups],
                        ['servers', counts.servers],
                        ['tasks', counts.tasks],
                        ['destinations', counts.destinations],
                        ['versions', snapshot.versions],
                      ] as const
                    ).map(([k, n]) => (
                      <li key={k} className="rounded-md border border-border-1 bg-bg-1 p-3">
                        <span className="num block text-2xl font-semibold text-fg-1">{n}</span>
                        <span className="text-xs text-fg-3">{t(`recovery.${k}`, { count: n })}</span>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-sm text-fg-2">{t('recovery.noConfig')}</p>
                )}
                {snapshot.lastCopyAt && <p className="text-sm text-fg-2">{t('recovery.lastCopy', { when: formatRelative(snapshot.lastCopyAt, now, locale) })}</p>}
                <p className="flex items-center gap-2 text-sm text-fg-2">
                  <Lock size={13} aria-hidden />
                  {snapshot.encrypted ? t('recovery.secretsTravel') : t('recovery.secretsMissing')}
                </p>
                {snapshot.unauthenticated && (
                  <p className="flex items-start gap-2 text-sm text-warn" role="note" data-testid="recovery-unauthenticated">
                    <AlertTriangle size={14} className="mt-0.5 shrink-0" aria-hidden />
                    {t('recovery.unauthenticated')}
                  </p>
                )}
                <p className="text-xs text-fg-3">{t('recovery.pausedNote')}</p>
                {busy && <p className="text-sm text-fg-2">{t('recovery.working')}</p>}
              </div>
            )}
            {step === 'done' && result && (
              <div className="flex flex-col items-start gap-3" data-testid="recovery-done">
                <StepHeading className="flex items-center gap-2 text-lg font-semibold text-fg-1">
                  <CheckCircle2 size={20} aria-hidden className="text-ok" />
                  {t('recovery.doneTitle')}
                </StepHeading>
                <p className="text-sm text-fg-2">
                  {t('recovery.doneBody', {
                    servers: t('recovery.servers', { count: result.imported ? result.imported.servers.created + result.imported.servers.copied : 0 }),
                    tasks: t('recovery.tasks', { count: result.imported ? result.imported.tasks.created + result.imported.tasks.copied : 0 }),
                    versions: t('recovery.versions', { count: result.rebuilt.added }),
                  })}
                </p>
                <p className="text-xs text-fg-3">{t('recovery.pausedNote')}</p>
              </div>
            )}
          </motion.div>
        </AnimatePresence>
      </form>
    </Dialog>
  );
}

/** Step title that takes the focus when the step appears (also announced through the live region). */
function StepHeading({ children, className }: { children: ReactNode; className?: string }) {
  const ref = useStepTitleFocus();
  return (
    <h3 ref={ref} tabIndex={-1} data-step-title className={className}>
      {children}
    </h3>
  );
}
