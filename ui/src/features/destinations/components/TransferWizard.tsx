/**
 * "Transferir a otro destino…" (SDD §6.11.2): Destino nuevo (one of the others, with its
 * icon, state and space, or "Crear uno nuevo") → Qué (Mover o Copiar; every task or some;
 * "Usar el destino nuevo en las tareas"; "Quitar el destino antiguo al terminar") → Resumen
 * (versions, size, estimated time, space, FAT32 and what changes in each task). Starting it
 * queues the transfer: the dock and the schematic show it running.
 */
import { AlertTriangle, ArrowLeft, ArrowRight, ArrowRightLeft, Check, Info, Plus } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useId, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Badge, Button, Checkbox, ConfirmDialog, Dialog, Segmented, Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useStepTitleFocus } from '@/design-system/useStepTitleFocus';
import type { DestinationDto, TransferPreviewDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes, formatEta } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useDestinationDetail, useDestinations, useTransferDestination, useTransferPreview } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { statusTone } from '../model/destinations';
import {
  EMPTY_DRAFT,
  draftPlanIds,
  needsDecryptConfirmation,
  transferIssues,
  transferRequest,
  transferTargets,
  transferWarnings,
  withMode,
  type TransferDraft,
} from '../model/transfer';
import { askUnlockIfLocked, useUnlockUi } from '../unlock';
import { useDestinationsUi } from '../store';
import { StatusLabel } from './DestinationCard';
import { DestinationIcon } from './DestinationIcon';

const STEPS = ['target', 'what', 'summary'] as const;
type Step = (typeof STEPS)[number];

export function TransferWizard() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const { reduced } = useMotionPreference();
  const fromId = useDestinationsUi((s) => s.transferFrom);
  const close = useDestinationsUi((s) => s.openTransfer);
  const openWizard = useDestinationsUi((s) => s.openWizard);
  const destinations = useDestinations();
  const detail = useDestinationDetail(fromId);
  const start = useTransferDestination();
  const ask = useUnlockUi((s) => s.ask);
  const toast = useToasts((s) => s.push);
  const [step, setStep] = useState<Step>('target');
  const [draft, setDraft] = useState<TransferDraft>(EMPTY_DRAFT);
  const [dirty, setDirty] = useState(false);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const updateDraft = (next: TransferDraft) => {
    setDirty(true);
    setDraft(next);
  };

  // A new source starts a fresh wizard (adjusted while rendering).
  const [seen, setSeen] = useState(fromId);
  if (seen !== fromId) {
    setSeen(fromId);
    setStep('target');
    setDraft(EMPTY_DRAFT);
    setDirty(false);
    setConfirmDiscard(false);
  }

  const from = destinations.data?.find((d) => d.id === fromId);
  const targets = transferTargets(destinations.data ?? [], fromId ?? '');
  const planIds = draftPlanIds(draft);
  const preview = useTransferPreview(fromId && draft.toId && step === 'summary' ? { fromId, toId: draft.toId, mode: draft.mode, ...(planIds ? { planIds } : {}) } : null);
  const index = STEPS.indexOf(step);
  const plans = detail.data?.plans ?? [];
  const issues = preview.data ? transferIssues(preview.data, draft) : [];
  const canNext = step === 'target' ? draft.toId !== '' : step === 'what' ? draft.scope === 'all' || draft.planIds.length > 0 : false;
  const formId = useId();
  const stepTitle = t(`transfer.steps.${step}`);
  const goNext = () => setStep(STEPS[index + 1] ?? 'summary');
  const requestClose = () => (dirty ? setConfirmDiscard(true) : close(null));

  const submit = () => {
    if (!fromId || !preview.data || issues.length > 0) return;
    start.mutate(transferRequest(fromId, draft), {
      onSuccess: () => {
        toast({ tone: 'info', text: t('transfer.started', { from: preview.data?.fromName ?? '', to: preview.data?.toName ?? '' }) });
        close(null);
      },
      onError: (e) => {
        // The source is encrypted and locked: unlock it, then start again.
        if (askUnlockIfLocked(e, () => void preview.refetch())) return;
        toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) });
      },
    });
  };

  return (
    <>
    <Dialog
      open={fromId !== null}
      onOpenChange={(o) => !o && requestClose()}
      title={t('transfer.title', { name: from?.name ?? '' })}
      description={t('wizard.stepOf', { n: index + 1, total: STEPS.length })}
      icon={<ArrowRightLeft size={18} />}
      size="lg"
      footer={
        <div className="flex w-full items-center justify-between gap-2">
          <Button variant="ghost" icon={<ArrowLeft size={14} aria-hidden />} disabled={index === 0} onClick={() => setStep(STEPS[index - 1] ?? 'target')}>
            {t('wizard.back')}
          </Button>
          {step !== 'summary' ? (
            <Button variant="primary" type="submit" form={formId} icon={<ArrowRight size={14} aria-hidden />} disabled={!canNext}>
              {t('wizard.next')}
            </Button>
          ) : (
            <Button
              variant="primary"
              icon={<Check size={14} aria-hidden />}
              disabled={!preview.data || issues.length > 0 || start.isPending || needsDecryptConfirmation(preview.data, draft) || preview.data.needsUnlock}
              onClick={submit}
              data-testid="transfer-start"
            >
              {t(draft.mode === 'move' ? 'transfer.startMove' : 'transfer.startCopy')}
            </Button>
          )}
        </div>
      }
    >
      <form
        noValidate
        id={formId}
        className="flex flex-col gap-5"
        data-testid="transfer-wizard"
        onSubmit={(e) => {
          e.preventDefault();
          goNext();
        }}
      >
        <p className="sr-only" aria-live="polite">
          {t('wizard.stepAnnounce', { n: index + 1, total: STEPS.length, title: stepTitle })}
        </p>
        <ol className="flex gap-2" aria-label={t('transfer.title', { name: from?.name ?? '' })}>
          {STEPS.map((s, i) => (
            <li
              key={s}
              aria-current={s === step ? 'step' : undefined}
              className={cx(
                'flex-1 border-t-2 pt-1.5 text-xs',
                s === step ? 'border-info text-fg-1' : i < index ? 'border-border-2 text-fg-2' : 'border-border-1 text-fg-3',
              )}
            >
              {t(`transfer.steps.${s}`)}
            </li>
          ))}
        </ol>
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={step}
            initial={reduced ? { opacity: 0 } : { opacity: 0, x: 16 }}
            animate={{ opacity: 1, x: 0 }}
            exit={reduced ? { opacity: 0 } : { opacity: 0, x: -16 }}
            transition={reduced ? reducedPreset : smooth}
          >
            {step === 'target' && (
              <div className="flex flex-col gap-3">
                <StepHeading className="text-lg font-semibold">{t('transfer.steps.target')}</StepHeading>
                <p className="text-sm text-fg-2">{t('transfer.targetHint')}</p>
                <div className="grid grid-cols-[repeat(auto-fill,minmax(240px,1fr))] gap-2" role="radiogroup" aria-label={t('transfer.steps.target')}>
                  {targets.map((d) => (
                    <TargetOption key={d.id} destination={d} selected={draft.toId === d.id} onSelect={() => updateDraft({ ...draft, toId: d.id })} />
                  ))}
                  <button
                    type="button"
                    onClick={() => openWizard()}
                    className="flex items-center gap-3 rounded-md border border-dashed border-border-2 px-3 py-3 text-left text-sm text-fg-2 hover:border-info hover:text-fg-1"
                  >
                    <Plus size={16} aria-hidden />
                    {t('transfer.createNew')}
                  </button>
                </div>
              </div>
            )}

            {step === 'what' && (
              <div className="flex flex-col gap-5">
                <StepHeading className="text-lg font-semibold">{t('transfer.steps.what')}</StepHeading>
                <Segmented
                  label={t('transfer.mode')}
                  value={draft.mode}
                  onChange={(mode) => updateDraft(withMode(draft, mode))}
                  options={[
                    { value: 'move', label: t('transfer.move') },
                    { value: 'copy', label: t('transfer.copy') },
                  ]}
                />
                <p className="text-sm text-fg-3">{t(draft.mode === 'move' ? 'transfer.moveHint' : 'transfer.copyHint')}</p>
                <Segmented
                  label={t('transfer.scope')}
                  value={draft.scope}
                  onChange={(scope) => updateDraft({ ...draft, scope })}
                  options={[
                    { value: 'all', label: t('transfer.scopeAll') },
                    { value: 'some', label: t('transfer.scopeSome') },
                  ]}
                />
                {draft.scope === 'some' && (
                  <ul className="flex flex-col gap-1.5" aria-label={t('transfer.scopeSome')}>
                    {plans.map((p) => (
                      <li key={p.planId} className="flex items-center gap-2 text-sm">
                        <Checkbox
                          checked={draft.planIds.includes(p.planId)}
                          onChange={(on) =>
                            updateDraft({ ...draft, planIds: on ? [...draft.planIds, p.planId] : draft.planIds.filter((x) => x !== p.planId) })
                          }
                          label={p.planName}
                        />
                        <span className="text-fg-1">{p.planName}</span>
                        <span className="text-fg-3">· {p.serverName}</span>
                      </li>
                    ))}
                  </ul>
                )}
                <label className="flex items-center gap-3 text-sm">
                  <Switch checked={draft.retargetPlans} onCheckedChange={(retargetPlans) => updateDraft({ ...draft, retargetPlans })} label={t('transfer.retarget')} />
                  {t('transfer.retarget')}
                </label>
                {draft.mode === 'move' && (
                  <label className="flex items-center gap-3 text-sm">
                    <Switch checked={draft.removeSource} onCheckedChange={(removeSource) => updateDraft({ ...draft, removeSource })} label={t('transfer.removeSource')} />
                    {t('transfer.removeSource')}
                  </label>
                )}
              </div>
            )}

            {step === 'summary' && (
              <div className="flex flex-col gap-4" data-testid="transfer-summary">
                <StepHeading className="text-lg font-semibold">{t('transfer.steps.summary')}</StepHeading>
                {preview.isPending && <p className="text-sm text-fg-3">{t('transfer.calculating')}</p>}
                {preview.isError && <p className="text-sm text-err">{errorText(tr, preview.error)}</p>}
                {preview.data && <Summary preview={preview.data} draft={draft} onDraft={updateDraft} onUnlock={() => fromId && ask(fromId, () => void preview.refetch())} />}
              </div>
            )}
          </motion.div>
        </AnimatePresence>
      </form>
    </Dialog>
    <ConfirmDialog
      open={confirmDiscard}
      onOpenChange={setConfirmDiscard}
      title={t('wizard.discard.title')}
      confirmLabel={t('wizard.discard.confirm')}
      onConfirm={() => {
        setConfirmDiscard(false);
        close(null);
      }}
    >
      {t('wizard.discard.body')}
    </ConfirmDialog>
    </>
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

function TargetOption({ destination: d, selected, onSelect }: { destination: DestinationDto; selected: boolean; onSelect: () => void }) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const tone = statusTone(d);
  return (
    <button
      type="button"
      role="radio"
      aria-checked={selected}
      onClick={onSelect}
      data-testid={`transfer-target-${d.id}`}
      className={cx(
        'flex items-center gap-3 rounded-md border px-3 py-2.5 text-left',
        selected ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
        tone === 'warn' && !selected && 'opacity-80',
      )}
    >
      <span className="grid size-8 shrink-0 place-items-center rounded-full bg-bg-1 ring-1 ring-border-1">
        <DestinationIcon kind={d.kind} size={15} />
      </span>
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium text-fg-1">{d.name}</span>
        <span className="flex items-center gap-2">
          <StatusLabel destination={d} />
          {d.freeBytes !== undefined && <span className="tnum text-xs text-fg-3">{t('transfer.free', { size: formatBytes(d.freeBytes, locale) })}</span>}
        </span>
      </span>
    </button>
  );
}

function Summary({
  preview: p,
  draft,
  onDraft,
  onUnlock,
}: {
  preview: TransferPreviewDto;
  draft: TransferDraft;
  onDraft: (draft: TransferDraft) => void;
  onUnlock: () => void;
}) {
  const { t } = useTranslation('destinations');
  const locale = useLocale();
  const bytes = (n: number) => formatBytes(n, locale);
  const issues = transferIssues(p, draft);
  const warnings = transferWarnings(p);
  const room = [p.freeBytes, p.quotaLeftBytes].filter((x): x is number => x !== undefined);
  return (
    <>
      <div className="flex items-center gap-3 text-sm">
        <Badge tone="neutral">{p.fromName}</Badge>
        <ArrowRight size={14} aria-hidden className="text-fg-3" />
        <Badge tone="info">{p.toName}</Badge>
        <span className="text-fg-3">· {t(draft.mode === 'move' ? 'transfer.move' : 'transfer.copy')}</span>
      </div>
      <dl className="grid grid-cols-[200px_1fr] gap-x-4 gap-y-2 text-sm">
        <dt className="text-fg-3">{t('transfer.summary.versions')}</dt>
        <dd className="tnum font-medium" data-testid="transfer-summary-versions">
          {t('transfer.summary.versionsValue', { count: p.versions, size: bytes(p.bytes) })}
        </dd>
        {p.alreadyPresent > 0 && (
          <>
            <dt className="text-fg-3">{t('transfer.summary.present')}</dt>
            <dd className="tnum">{t('transfer.summary.presentValue', { count: p.alreadyPresent, size: bytes(p.alreadyPresentBytes) })}</dd>
          </>
        )}
        <dt className="text-fg-3">{t('transfer.summary.time')}</dt>
        <dd className="num">
          {p.estimatedSeconds > 0 ? `~${formatEta(p.estimatedSeconds)}` : t('transfer.summary.instant')}
          {p.estimateApproximate && <span className="text-fg-3"> · {t('transfer.summary.approximate')}</span>}
        </dd>
        <dt className="text-fg-3">{t('transfer.summary.space')}</dt>
        <dd className={cx('num', !p.fits && 'text-err')}>
          {room.length > 0 ? t('transfer.summary.spaceValue', { free: bytes(Math.min(...room)) }) : t('card.spaceUnknown')}
          {p.quotaLeftBytes !== undefined && <span className="text-fg-3"> · {t('transfer.summary.quotaLeft', { size: bytes(p.quotaLeftBytes) })}</span>}
        </dd>
      </dl>
      {p.plans.length > 0 && (
        <section>
          <h4 className="mb-2 text-sm font-semibold text-fg-1">{t('transfer.summary.plans')}</h4>
          <ul className="divide-y divide-border-1 rounded-md border border-border-1" data-testid="transfer-plan-changes">
            {p.plans.map((plan) => (
              <li key={plan.planId} className="flex items-center gap-3 px-3 py-2 text-sm">
                <span className="min-w-0 flex-1 truncate">
                  <span className="font-medium text-fg-1">{plan.planName}</span>
                  {plan.serverName && <span className="text-fg-3"> · {plan.serverName}</span>}
                </span>
                <span className="text-xs text-fg-2">
                  {draft.retargetPlans ? t(`transfer.change.${changeKey(plan.change)}`, { to: p.toName }) : t('transfer.change.keep')}
                </span>
                <span className="num w-20 text-right text-xs text-fg-3">{bytes(plan.bytes)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {/* Encryption (SDD §6.11.2): re-encrypted, needs the source unlocked, or left in clear. */}
      {(p.reencrypts || p.needsUnlock || p.decrypts) && (
        <section className="flex flex-col gap-2 rounded-md border border-border-1 p-3 text-sm" data-testid="transfer-encryption">
          {p.reencrypts && !p.decrypts && <p className="text-fg-2">{t('crypto.transferReencrypts', { to: p.toName })}</p>}
          {p.needsUnlock && (
            <p className="flex items-center gap-2 text-fg-1">
              <span className="min-w-0 flex-1">{t('crypto.transferNeedsUnlock', { from: p.fromName })}</span>
              <Button size="sm" onClick={onUnlock} data-testid="transfer-unlock">
                {t('crypto.actions.unlock')}
              </Button>
            </p>
          )}
          {p.decrypts && (
            <label className="flex items-start gap-2 text-fg-1">
              <Checkbox checked={draft.allowDecrypt === true} onChange={(allowDecrypt) => onDraft({ ...draft, allowDecrypt })} label={t('crypto.transferDecrypt', { to: p.toName })} />
              <span>{t('crypto.transferDecrypt', { to: p.toName })}</span>
            </label>
          )}
        </section>
      )}
      {(issues.length > 0 || warnings.length > 0) && (
        <ul className="flex flex-col gap-1.5 text-sm" aria-live="polite">
          {issues.map((i) => (
            <li key={i} className="flex items-center gap-2 text-err">
              <AlertTriangle size={14} aria-hidden />
              {t(`transfer.issues.${i}`, { from: p.fromName, to: p.toName })}
            </li>
          ))}
          {warnings.map((w) => (
            <li key={w} className="flex items-center gap-2 text-warn">
              <Info size={14} aria-hidden />
              {t(`transfer.warnings.${w}`, { count: p.tooLarge.length, to: p.toName })}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/** The change of a task (`replace` | `promote` | `merge` | `keep`), as an i18n key. */
function changeKey(change: string): 'replace' | 'promote' | 'merge' | 'keep' {
  return change === 'replace' || change === 'promote' || change === 'merge' ? change : 'keep';
}
