/**
 * The restore wizard (SDD §14.9), embedded in the Restore screen: a 5-step stepper (Qué,
 * Cuándo, Dónde, Seguridad, Resumen) with a directional slide between steps, live validation
 * with `PreviewRestore`, and presets (a version of the registry or "Deshacer" open with the
 * first two steps done).
 */
import { ArrowLeft, ArrowRight, CircleAlert, LoaderCircle, RotateCcw } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useId, useMemo, useReducer, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Button, Skeleton } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useDebounced } from '@/features/catalog/hooks/useDebounced';
import type { RestorePreviewRequestDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useNow } from '@/lib/hooks';
import { useRestorePlan, useRestorePreview, useSchematic, useServers, useStartRestore } from '@/lib/ipc';
import { askUnlockIfLocked } from '@/features/destinations/unlock';
import { useToasts } from '@/shell/toasts';
import { draftFromPreset, draftToItems, isDestructive, reduce, resolution, STEPS, withTargets, type StepId } from '../../model/draft';
import { firstInvalidStep, stepIssues, type ValidationContext } from '../../model/validation';
import type { WizardRequest } from '../../store';
import '../../restore.css';
import { RestoreStepper } from './RestoreStepper';
import { StepSafety } from './StepSafety';
import { StepSummary } from './StepSummary';
import { StepWhat } from './StepWhat';
import { StepWhen } from './StepWhen';
import { StepWhere, type WhereItem } from './StepWhere';

function initialStep(request: WizardRequest): StepId {
  if (request.preset.versionIds && request.preset.versionIds.length > 0) return 'where';
  return request.preset.serverId ? 'when' : 'what';
}

export function RestoreWizard({ request, onStarted }: { request: WizardRequest; onStarted: (restoreId: string) => void }) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const toast = useToasts((s) => s.push);
  const servers = useServers();
  const schematic = useSchematic();
  const now = useNow(60_000);
  const [draft, dispatch] = useReducer(reduce, request.preset, (p) => draftFromPreset(p, undefined));
  const [step, setStep] = useState<StepId>(() => initialStep(request));
  const [direction, setDirection] = useState(1);
  const [attempted, setAttempted] = useState<ReadonlySet<StepId>>(new Set());
  const plan = useRestorePlan(draft.serverId);
  const lanes = plan.data && plan.data.serverId === draft.serverId ? plan.data.lanes : undefined;
  const server = servers.data?.find((s) => s.id === draft.serverId);
  const tones = useIdentityTones(server?.identity.hue);

  // A preset fills the draft once the lanes of its server are known.
  const hydrated = useRef(!request.preset.serverId);
  // A server picked in "Qué": every resource is chosen until the user narrows it.
  const selectAll = useRef(false);
  const refetched = useRef(false);
  const { isFetching: fetchingLanes, refetch: refetchLanes } = plan;
  useEffect(() => {
    if (!lanes) return;
    if (!hydrated.current) {
      // Versions newer than the cached lanes (the safety backup of "Deshacer"): fetch them first.
      const known = new Set(lanes.flatMap((l) => l.versions.map((v) => v.id)));
      if ((request.preset.versionIds ?? []).some((id) => !known.has(id))) {
        if (fetchingLanes) return;
        if (!refetched.current) {
          refetched.current = true;
          void refetchLanes();
          return;
        }
      }
      hydrated.current = true;
      const d = draftFromPreset(request.preset, lanes);
      dispatch({ type: 'reset', draft: d.planIds.length > 0 ? d : withTargets({ ...d, planIds: lanes.map((l) => l.planId) }, lanes) });
    } else if (selectAll.current) {
      selectAll.current = false;
      dispatch({ type: 'plans', planIds: lanes.map((l) => l.planId), lanes });
    }
  }, [lanes, request.preset, fetchingLanes, refetchLanes]);

  const chosen = useMemo(() => (lanes ?? []).filter((l) => draft.planIds.includes(l.planId)), [lanes, draft.planIds]);
  const res = useMemo(() => resolution(draft, lanes ?? [], now), [draft, lanes, now]);

  // Live validation: the backend previews what the request would do (debounced while typing).
  const req = useMemo<RestorePreviewRequestDto | null>(() => {
    if (!lanes) return null;
    const items = draftToItems(draft, lanes, 'assume', now);
    return items.length > 0 ? { items, safetyBackup: draft.safetyBackup } : null;
  }, [draft, lanes, now]);
  const reqKey = JSON.stringify(req);
  const debouncedKey = useDebounced(reqKey, 250);
  const debouncedReq = useMemo<RestorePreviewRequestDto | null>(() => (debouncedKey === reqKey ? req : null), [debouncedKey, reqKey, req]);
  const previewOn = step !== 'what' && step !== 'when';
  const preview = useRestorePreview(previewOn ? (debouncedReq ?? null) : null);
  const fresh = Boolean(preview.data) && !preview.isPlaceholderData && debouncedKey === reqKey && !preview.isFetching;

  const items: WhereItem[] = chosen.flatMap((lane) => {
    const version = res.picked[lane.planId];
    const target = draft.targets[lane.planId];
    if (!version || !target) return [];
    const index = draft.planIds.indexOf(lane.planId);
    return [{ lane, version, target, preview: preview.data?.items[index] }];
  });

  const ctx: ValidationContext = { lanes: lanes ?? [], servers: servers.data ?? [], preview: preview.data, previewFresh: fresh, now };
  const index = STEPS.indexOf(step);
  const issues = stepIssues(step, draft, ctx);
  const valid = new Set(STEPS.filter((s) => s !== 'summary' && stepIssues(s, draft, ctx).length === 0));
  const reachable = new Set<StepId>();
  for (const [i, s] of STEPS.entries()) if (i <= index || STEPS.slice(0, i).every((p) => valid.has(p))) reachable.add(s);
  const destructive = items.some((i) => i.preview?.destructive ?? isDestructive(i.target));

  const goto = (next: StepId) => {
    setDirection(STEPS.indexOf(next) >= index ? 1 : -1);
    setStep(next);
  };
  const next = () => {
    // The checks that need the backend do not block moving on: the summary waits for them.
    const blocking = issues.filter((i) => i !== 'previewPending');
    if (blocking.length > 0) {
      setAttempted((prev) => new Set(prev).add(step));
      return;
    }
    const n = STEPS[index + 1];
    if (n) goto(n);
  };

  const start = useStartRestore();
  const submitting = useRef(false);
  const submit = () => {
    if (submitting.current || !lanes) return;
    const bad = firstInvalidStep(draft, ctx);
    if (bad) {
      setAttempted((prev) => new Set(prev).add(bad));
      goto(bad);
      return;
    }
    if (stepIssues('summary', draft, ctx).length > 0) return;
    submitting.current = true;
    const title = chosen.map((l) => l.title).join(' + ');
    start.mutate(
      {
        items: draftToItems(draft, lanes, 'typed', now),
        ...(chosen.length > 1 ? { pointInTime: new Date(draft.at ?? now).toISOString() } : {}),
        safetyBackup: draft.safetyBackup,
      },
      {
        onSuccess: (id) => {
          toast({ tone: 'info', text: t('restore.toast.started', { title }) });
          onStarted(id);
        },
        onError: (e) => {
          submitting.current = false;
          // An encrypted copy and its destination is locked: ask for its password, then again.
          if (askUnlockIfLocked(e, submit)) return;
          toast({ tone: 'err', text: t('restore.toast.failed', { message: errorText(t, e) }) });
        },
      },
    );
  };

  const slide = {
    enter: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * 48 }),
    center: { opacity: 1, x: 0 },
    exit: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * -48 }),
  };
  const shownIssue = step === 'summary' ? issues.find((i) => i === 'problem') : attempted.has(step) ? issues.find((i) => i !== 'previewPending') : undefined;
  const loadingLanes = draft.serverId !== null && !lanes;
  const formId = useId();
  const stepTitle = t(`restore.wizard.steps.${step}`);

  return (
    <section
      aria-label={t('restore.wizard.label')}
      className="flex h-[min(700px,calc(100dvh-196px-var(--dock-h,0px)))] min-h-0 overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float"
      data-testid="restore-wizard"
    >
      <aside className="flex min-h-0 w-[232px] shrink-0 flex-col overflow-y-auto border-r border-border-1 bg-bg-0/40 px-5 py-6">
        <h2 className="text-lg font-semibold tracking-[-0.02em]">{t('restore.newRestore')}</h2>
        <p className="num mt-1 text-xs text-fg-3" aria-hidden>
          {t('restore.wizard.stepOf', { n: index + 1, total: STEPS.length })}
        </p>
        <p className="sr-only" aria-live="polite">
          {t('restore.wizard.stepAnnounce', { n: index + 1, total: STEPS.length, title: stepTitle })}
        </p>
        <div className="mt-7">
          <RestoreStepper current={step} done={valid} reachable={reachable} onSelect={goto} />
        </div>
      </aside>
      <div className="flex min-w-0 flex-1 flex-col">
        <form
          noValidate
          id={formId}
          className="relative min-h-0 flex-1 overflow-hidden"
          onSubmit={(e) => {
            e.preventDefault();
            next();
          }}
        >
          <AnimatePresence mode="wait" initial={false} custom={direction}>
            <motion.div
              key={step}
              custom={direction}
              variants={slide}
              initial="enter"
              animate="center"
              exit="exit"
              transition={reduced ? reducedPreset : smooth}
              className="absolute inset-0 overflow-y-auto overscroll-contain px-9 pt-7 pb-8"
            >
              {step === 'what' && (
                <StepWhat
                  servers={servers.data ?? []}
                  serverId={draft.serverId}
                  lanes={lanes}
                  loadingLanes={loadingLanes}
                  planIds={draft.planIds}
                  onServer={(serverId) => {
                    selectAll.current = true;
                    dispatch({ type: 'server', serverId, lanes: [] });
                  }}
                  onPlans={(planIds) => lanes && dispatch({ type: 'plans', planIds, lanes })}
                />
              )}
              {step !== 'what' && loadingLanes && <LoadingStep />}
              {step === 'when' && lanes && (
                <StepWhen
                  lanes={chosen}
                  at={draft.at}
                  now={now}
                  pins={draft.pins}
                  resolution={res}
                  tones={tones}
                  onCursor={(at) => dispatch({ type: 'at', at })}
                  onPin={(planId, versionId) => dispatch({ type: 'pin', planId, versionId })}
                />
              )}
              {step === 'where' && lanes && server && (
                <StepWhere
                  items={items}
                  server={server}
                  servers={servers.data ?? []}
                  tones={tones}
                  checking={!fresh}
                  showIssues={attempted.has('where')}
                  onTarget={(planId, target) => dispatch({ type: 'target', planId, target })}
                />
              )}
              {step === 'safety' && lanes && (
                <StepSafety
                  items={items}
                  serverId={draft.serverId}
                  servers={servers.data ?? []}
                  safetyBackup={draft.safetyBackup}
                  confirm={draft.confirm}
                  showIssues={attempted.has('safety')}
                  onSafety={(on) => dispatch({ type: 'safety', on })}
                  onConfirm={(planId, text) => dispatch({ type: 'confirm', planId, text })}
                />
              )}
              {step === 'summary' && lanes && (
                <StepSummary
                  items={items}
                  servers={servers.data ?? []}
                  local={schematic.data?.localNode}
                  tones={tones}
                  preview={fresh ? preview.data : undefined}
                  safetyBackup={draft.safetyBackup}
                  pointInTime={draft.at ?? now}
                  onEdit={goto}
                />
              )}
            </motion.div>
          </AnimatePresence>
        </form>
        <footer className="flex shrink-0 items-center gap-3 border-t border-border-1 px-9 py-4">
          <AnimatePresence mode="wait" initial={false}>
            {shownIssue && (
              <motion.p
                key={shownIssue}
                role="alert"
                initial={{ opacity: 0, y: reduced ? 0 : 3 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0 }}
                transition={reduced ? reducedPreset : quick}
                className="flex min-w-0 items-center gap-2 text-sm text-err"
              >
                <CircleAlert size={15} className="shrink-0" aria-hidden />
                <span className="truncate">{t(`restore.wizard.issues.${shownIssue}`)}</span>
              </motion.p>
            )}
            {step === 'summary' && !shownIssue && !fresh && (
              <motion.p key="checking" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} className="flex items-center gap-2 text-sm text-fg-3">
                <LoaderCircle size={14} className="loop-spin" aria-hidden />
                {t('restore.wizard.issues.previewPending')}
              </motion.p>
            )}
          </AnimatePresence>
          <div className="ml-auto flex items-center gap-2">
            {index > 0 && (
              <Button variant="ghost" icon={<ArrowLeft size={14} aria-hidden />} onClick={() => goto(STEPS[index - 1] ?? 'what')}>
                {t('restore.wizard.back')}
              </Button>
            )}
            {step !== 'summary' ? (
              <Button variant="primary" type="submit" form={formId} disabled={step !== 'what' && loadingLanes}>
                {t('restore.wizard.next')}
                <ArrowRight size={14} aria-hidden />
              </Button>
            ) : (
              <Button
                variant={destructive ? 'dangerSolid' : 'primary'}
                icon={start.isPending ? <LoaderCircle size={14} className="loop-spin" aria-hidden /> : <RotateCcw size={14} aria-hidden />}
                disabled={start.isPending || stepIssues('summary', draft, ctx).length > 0 || firstInvalidStep(draft, ctx) !== undefined}
                onClick={submit}
                data-destructive={destructive || undefined}
              >
                {start.isPending ? t('restore.wizard.restoring') : t('restore.wizard.restore')}
              </Button>
            )}
          </div>
        </footer>
      </div>
    </section>
  );
}

function LoadingStep() {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-4" aria-busy aria-label={t('restore.wizard.loading')}>
      <Skeleton className="h-8 w-72" />
      <Skeleton className="h-44 w-full" />
      <Skeleton className="h-16 w-full" />
    </div>
  );
}
