/**
 * The task wizard (SDD §14.4): a 6-step stepper with a directional slide
 * between steps. Create mode builds a `PlanInputDto`; edit mode loads the task
 * (server and resource read-only) and saves a `PlanUpdateDto`.
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import { ArrowLeft, ArrowRight, CircleAlert, Play, Save, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useDeferredValue, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { Button, ConfirmDialog, IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { PlanDto, RetentionPreviewRequestDto, ServerDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import {
  useBrowseSource,
  useCreatePlan,
  useDuplicatePlan,
  useFileSelectionPreview,
  useRetentionPreview,
  useRunPlanNow,
  useSchematic,
  useUpdatePlan,
} from '@/lib/ipc';
import { useNow } from '@/lib/hooks';
import { useDestinations, useLocateVolume } from '@/lib/ipc-destinations';
import { draftToSchedule } from '@/lib/schedule';
import { useToasts } from '@/shell/toasts';
import { useWizardDraft } from '../../hooks/useWizardDraft';
import { accessFor, canEditSelection, draftAccess, draftToInput, draftToUpdate, STEPS, suggestName, uniqueName, type StepId, type WizardDraft } from '../../model/draft';
import { estimateStoredBytes } from '../../model/estimate';
import { isAbsolutePath, normalizeRoot } from '../../model/paths';
import { supportsIncremental, versionBytesFor } from '@/features/incremental/model';
import { firstInvalidStep, invalidGlobs, stepIssues, type ValidationContext, type WizardIssue } from '../../model/validation';
import { selectedTables } from '../../model/selection';
import { StepDestinations } from './StepDestinations';
import { StepOptions } from './StepOptions';
import { StepResource } from './StepResource';
import { StepRetention } from './StepRetention';
import { StepSchedule } from './StepSchedule';
import { StepServer } from './StepServer';
import { StepSummary } from './StepSummary';
import { Stepper } from './Stepper';

export interface TaskWizardProps {
  initial: WizardDraft;
  initialStep: StepId;
  servers: ServerDto[];
  plans: PlanDto[];
  /** Edit mode: the task being edited. */
  plan?: PlanDto;
  onClose: () => void;
}

export function TaskWizard({ initial, initialStep, servers, plans, plan, onClose }: TaskWizardProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const toast = useToasts((s) => s.push);
  const { draft, step, direction, dirty, dispatch, goto } = useWizardDraft(initial, initialStep);
  const [attempted, setAttempted] = useState<Set<StepId>>(new Set());
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const editing = plan !== undefined;
  const server = servers.find((s) => s.id === draft.serverId);
  const accesses = useMemo(() => server?.accesses ?? [], [server]);
  const access = draftAccess(draft, accesses);
  const schematic = useSchematic();
  const create = useCreatePlan();
  const update = useUpdatePlan();
  const run = useRunPlanNow();
  const duplicate = useDuplicatePlan();

  // A kind the server can not provide → switch to the one it can.
  useEffect(() => {
    if (!server || editing || draft.dockerVolume) return;
    if (!accessFor(draft.kind, server.accesses, draft.sqlite)) {
      // A server without a database server starts on its files; choosing "Base de datos" there
      // opens its SQLite files (StepResource, ADR-007).
      const other = draft.kind === 'database' ? 'files' : 'database';
      if (accessFor(other, server.accesses)) dispatch({ type: 'kind', kind: other });
    }
  }, [server, draft.kind, draft.sqlite, draft.dockerVolume, editing, dispatch]);

  // Suggested name until the user types one.
  const suggestion = uniqueName(
    suggestName(draft, accesses),
    plans.filter((p) => p.serverId === draft.serverId && p.id !== plan?.id).map((p) => p.name),
  );
  useEffect(() => {
    if (!draft.nameTouched && suggestion && suggestion !== draft.name) dispatch({ type: 'name', name: suggestion, touched: false });
  }, [suggestion, draft.nameTouched, draft.name, dispatch]);

  // Live data the steps and estimates need.
  const root = useDeferredValue(draft.root.trim());
  const filesReq =
    draft.kind === 'files' && !draft.dockerVolume && server && access && isAbsolutePath(root)
      ? {
          serverId: server.id,
          access,
          root: normalizeRoot(root),
          include: draft.include,
          exclude: draft.exclude,
          respectArkaignore: draft.respectArkaignore,
          respectGitignore: draft.respectGitignore,
        }
      : null;
  const filePreview = useFileSelectionPreview(filesReq);
  // A local root on a removable volume keeps its UUID (SDD §6.3.1).
  // A SQLite file of this computer may live on a removable volume too.
  const sqliteFile = draft.kind === 'database' && draft.sqlite ? draft.sqlitePath.trim() : '';
  const located = useLocateVolume(
    access === 'local' && !editing
      ? draft.kind === 'files' && isAbsolutePath(root)
        ? normalizeRoot(root)
        : isAbsolutePath(sqliteFile)
          ? normalizeRoot(sqliteFile)
          : null
      : null,
  );
  useEffect(() => {
    if (editing || access !== 'local' || (draft.kind !== 'files' && !draft.sqlite)) return;
    const v = located.data;
    if (!v) return;
    dispatch({
      type: 'volume',
      volume: v.removable && v.volume ? { uuid: v.volume.uuid, relativeRoot: v.relativeRoot, label: v.volume.name } : null,
    });
  }, [located.data, editing, draft.kind, draft.sqlite, access, dispatch]);
  const destinations = useDestinations();
  const destinationVolumes = useMemo(
    () => Object.fromEntries((destinations.data ?? []).map((d) => [d.id, d.location.volumeUuid])),
    [destinations.data],
  );
  const tables = useBrowseSource(
    draft.kind === 'database' && server && access && draft.database && !editing
      ? draft.sqlite
        ? { serverId: server.id, access, sqliteFile: normalizeRoot(draft.sqlitePath.trim()) }
        : { serverId: server.id, access, path: draft.database }
      : null,
  );
  const sourceBytes = useMemo(() => {
    if (draft.kind === 'files' && filePreview.data) return filePreview.data.bytes;
    if (editing) return plan.sizeBytes;
    if (tables.data?.kind !== 'tables' || !draft.database) return undefined;
    const names = tables.data.tables.map((x) => x.name);
    const chosen = selectedTables(draft, draft.database, names);
    return tables.data.tables.filter((x) => chosen.has(x.name) && !draft.structureOnly.includes(x.name)).reduce((s, x) => s + x.sizeBytes, 0);
  }, [editing, plan, draft, filePreview.data, tables.data]);
  // An incremental version adds what changed, not the whole source (SDD §7.5).
  const versionBytes =
    sourceBytes === undefined
      ? undefined
      : supportsIncremental(draft.kind) && draft.options.format === 'dedup'
        ? versionBytesFor('dedup', sourceBytes, draft.options)
        : estimateStoredBytes(draft.kind, sourceBytes, draft.options);
  const sourceFiles = filePreview.data?.files ?? (editing ? plan.itemCount : undefined);

  const now = useNow(60_000);
  const ctx: ValidationContext = {
    accesses,
    plans,
    ...(plan ? { planId: plan.id } : {}),
    ...(filesReq && filePreview.data && !filePreview.isPlaceholderData ? { selectedFiles: filePreview.data.files } : {}),
    destinationVolumes,
    now,
  };
  const issues = stepIssues(step, draft, ctx);
  const scheduleIssues = stepIssues('schedule', draft, ctx);
  const deferredPolicy = useDeferredValue(draft.retention);
  const previewReq: RetentionPreviewRequestDto = {
    policy: deferredPolicy,
    schedule: scheduleIssues.length === 0 ? draftToSchedule(draft.schedule) : { kind: 'manual' },
    ...(plan ? { planId: plan.id } : {}),
    ...(versionBytes !== undefined ? { versionBytes } : {}),
  };
  const retentionPreview = useRetentionPreview(step === 'retention' ? previewReq : null);

  const index = STEPS.indexOf(step);
  const valid = new Set(STEPS.filter((s) => s !== 'summary' && stepIssues(s, draft, ctx).length === 0));
  const reachable = new Set<StepId>();
  for (const [i, s] of STEPS.entries()) {
    if (editing || i <= index || STEPS.slice(0, i).every((p) => p === 'summary' || valid.has(p))) reachable.add(s);
  }
  // Editing, a files task can still change its selection (SDD §6.3.2).
  const locked = new Set<StepId>(editing ? (canEditSelection(draft) ? ['server'] : ['server', 'resource']) : []);

  const next = () => {
    if (issues.length > 0) {
      setAttempted((prev) => new Set(prev).add(step));
      return;
    }
    const n = STEPS[index + 1];
    if (n) goto(n);
  };

  const formId = useId();
  const stepTitle = t(`tasks.wizard.steps.${step}`);
  const issueText = (issue: WizardIssue) =>
    t(`tasks.wizard.issues.${issue}`, issue === 'badGlob' ? { pattern: invalidGlobs(draft).join(', ') } : {});

  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });

  // `isPending` only disables the buttons after a re-render: a double click would submit twice.
  const submitting = useRef(false);
  const failSubmit = (e: unknown) => {
    submitting.current = false;
    fail(e);
  };

  const submit = (copyNow: boolean) => {
    if (submitting.current) return;
    const bad = firstInvalidStep(draft, ctx);
    if (bad) {
      setAttempted((prev) => new Set(prev).add(bad));
      goto(bad);
      return;
    }
    if (plan) {
      submitting.current = true;
      update.mutate(
        { planId: plan.id, input: draftToUpdate(draft) },
        {
          onSuccess: () => {
            toast({ tone: 'ok', text: t('tasks.toast.saved', { name: draft.name.trim() }) });
            onClose();
          },
          onError: failSubmit,
        },
      );
      return;
    }
    if (!server) return;
    const input = draftToInput(draft, server);
    if (!input) return;
    submitting.current = true;
    create.mutate(input, {
      onSuccess: (planId) => {
        onClose();
        if (copyNow) {
          // The wizard unmounts now: `mutate` callbacks would be dropped, the promise is not.
          run.mutateAsync(planId).then(
            () => toast({ tone: 'ok', text: t('tasks.toast.createdCopying', { name: input.name }) }),
            fail,
          );
        } else {
          toast({ tone: 'ok', text: t('tasks.toast.created', { name: input.name }) });
        }
      },
      onError: failSubmit,
    });
  };

  const requestClose = () => (dirty ? setConfirmDiscard(true) : onClose());
  const pending = create.isPending || update.isPending;

  const slide = {
    enter: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * 48 }),
    center: { opacity: 1, x: 0 },
    exit: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * -48 }),
  };

  const title = editing ? t('tasks.wizard.editTitle', { name: plan.name }) : t('tasks.wizard.createTitle');

  return (
    <RadixDialog.Root open onOpenChange={(open) => !open && requestClose()}>
      <RadixDialog.Portal forceMount>
        <RadixDialog.Overlay asChild forceMount>
          <motion.div
            className="fixed inset-0 z-50 bg-[var(--scrim)] backdrop-blur-[2px]"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
          />
        </RadixDialog.Overlay>
        <div className="pointer-events-none fixed inset-0 z-50 grid place-items-center p-6">
          <RadixDialog.Content asChild forceMount aria-describedby={undefined} onPointerDownOutside={(e) => e.preventDefault()}>
            <motion.div
              className="pointer-events-auto flex h-[min(860px,calc(100vh-40px))] w-[min(1240px,calc(100vw-40px))] overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none"
              initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97, y: 12 }}
              animate={{ opacity: 1, scale: 1, y: 0 }}
              exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 6 }}
              transition={reduced ? reducedPreset : spring.soft}
            >
              <aside className="flex w-[248px] shrink-0 flex-col border-r border-border-1 bg-bg-0/40 px-5 py-6">
                <RadixDialog.Title className="text-lg font-semibold tracking-[-0.02em]">{title}</RadixDialog.Title>
                <p className="num mt-1 text-xs text-fg-3" aria-hidden>
                  {t('tasks.wizard.stepOf', { n: index + 1, total: STEPS.length })}
                </p>
                <p className="sr-only" aria-live="polite">
                  {t('tasks.wizard.stepAnnounce', { n: index + 1, total: STEPS.length, title: stepTitle })}
                </p>
                <div className="mt-7">
                  <Stepper current={step} done={valid} reachable={reachable} locked={locked} onSelect={goto} />
                </div>
              </aside>
              <div className="flex min-w-0 flex-1 flex-col">
                <div className="flex justify-end px-4 pt-3">
                  <IconButton label={t('tasks.wizard.close')} icon={<X size={16} />} onClick={requestClose} tooltip={false} />
                </div>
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
                      className="absolute inset-0 overflow-y-auto overscroll-contain px-9 pt-1 pb-8"
                    >
                      {step === 'server' && (
                        <StepServer servers={servers} selected={draft.serverId} locked={editing} onSelect={(serverId) => dispatch({ type: 'server', serverId })} />
                      )}
                      {step === 'resource' && (
                        <StepResource
                          server={server}
                          draft={draft}
                          dispatch={dispatch}
                          preview={filePreview.data}
                          readOnly={editing}
                          {...(plan
                            ? {
                                onDuplicate: () =>
                                  duplicate.mutate(plan.id, {
                                    onSuccess: () => {
                                      toast({ tone: 'info', text: t('tasks.toast.duplicated') });
                                      onClose();
                                    },
                                    onError: fail,
                                  }),
                              }
                            : {})}
                        />
                      )}
                      {step === 'schedule' && (
                        <StepSchedule
                          schedule={draft.schedule}
                          onChange={(schedule) => dispatch({ type: 'schedule', schedule })}
                          issues={issues}
                          removable={draft.volume?.label ?? null}
                        />
                      )}
                      {step === 'retention' && (
                        <StepRetention
                          policy={draft.retention}
                          onChange={(retention) => dispatch({ type: 'retention', retention })}
                          preview={retentionPreview.data}
                          loading={retentionPreview.isFetching}
                          issues={issues}
                          editing={editing}
                          versionBytes={versionBytes}
                        />
                      )}
                      {step === 'destinations' && (
                        <StepDestinations
                          targets={draft.targets}
                          destinations={destinations.data ?? []}
                          onChange={(targets) => dispatch({ type: 'targets', targets })}
                          issues={issues}
                          {...(plan ? { planId: plan.id } : {})}
                          {...(versionBytes !== undefined ? { versionBytes } : {})}
                        />
                      )}
                      {step === 'options' && (
                        <StepOptions
                          draft={draft}
                          dispatch={dispatch}
                          issues={attempted.has('options') ? issues : issues.filter((i) => i === 'nameTaken')}
                          sourceBytes={sourceBytes}
                          sourceFiles={sourceFiles}
                          {...(editing ? { originalFormat: plan.options.format ?? 'zip' } : {})}
                          accesses={accesses}
                        />
                      )}
                      {step === 'summary' && (
                        <StepSummary
                          draft={draft}
                          server={server}
                          local={schematic.data?.localNode}
                          editing={editing}
                          sourceBytes={sourceBytes}
                          destinations={destinations.data ?? []}
                          fileCount={sourceFiles}
                          onEdit={goto}
                        />
                      )}
                    </motion.div>
                  </AnimatePresence>
                </form>
                <footer className="flex shrink-0 items-center gap-3 border-t border-border-1 px-9 py-4">
                  <AnimatePresence mode="wait" initial={false}>
                    {attempted.has(step) && issues.length > 0 && step !== 'summary' && (
                      <motion.div
                        key={issues.join('|')}
                        role="alert"
                        initial={{ opacity: 0, y: reduced ? 0 : 3 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0 }}
                        transition={reduced ? reducedPreset : quick}
                        className="flex min-w-0 items-start gap-2 text-sm text-err"
                      >
                        <CircleAlert size={15} className="mt-0.5 shrink-0" aria-hidden />
                        <div className="min-w-0">
                          <p className="font-medium">{t('tasks.wizard.issuesCount', { count: issues.length })}</p>
                          <ul className="mt-1 list-disc space-y-0.5 pl-4">
                            {issues.map((issue) => (
                              <li key={issue}>{issueText(issue)}</li>
                            ))}
                          </ul>
                        </div>
                      </motion.div>
                    )}
                  </AnimatePresence>
                  <div className="ml-auto flex items-center gap-2">
                    {index > 0 && (
                      <Button variant="ghost" icon={<ArrowLeft size={14} aria-hidden />} onClick={() => goto(STEPS[index - 1] ?? 'server')}>
                        {t('tasks.wizard.back')}
                      </Button>
                    )}
                    {step !== 'summary' ? (
                      <Button variant="primary" type="submit" form={formId}>
                        {t('tasks.wizard.next')}
                        <ArrowRight size={14} aria-hidden />
                      </Button>
                    ) : editing ? (
                      <Button variant="primary" icon={<Save size={14} aria-hidden />} disabled={pending} onClick={() => submit(false)}>
                        {t('tasks.wizard.save')}
                      </Button>
                    ) : (
                      <>
                        <Button disabled={pending} onClick={() => submit(false)}>
                          {t('tasks.wizard.create')}
                        </Button>
                        <Button variant="primary" icon={<Play size={14} aria-hidden />} disabled={pending || !draft.enabled} onClick={() => submit(true)}>
                          {t('tasks.wizard.createAndRun')}
                        </Button>
                      </>
                    )}
                  </div>
                </footer>
              </div>
            </motion.div>
          </RadixDialog.Content>
        </div>
      </RadixDialog.Portal>
      <ConfirmDialog
        open={confirmDiscard}
        onOpenChange={setConfirmDiscard}
        title={t('tasks.wizard.discard.title')}
        confirmLabel={t('tasks.wizard.discard.confirm')}
        onConfirm={() => {
          setConfirmDiscard(false);
          onClose();
        }}
      >
        {t('tasks.wizard.discard.body')}
      </ConfirmDialog>
    </RadixDialog.Root>
  );
}
