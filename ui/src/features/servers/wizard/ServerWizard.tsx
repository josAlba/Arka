/**
 * The server wizard (SDD §14.4): create a server and add its accesses step by step, the same
 * pattern as the task wizard (a rail with the steps, a directional slide between them).
 *
 * 1. "Servidor": alias, host and, optionally, group and appearance.
 * 2. "¿Qué quieres configurar?": one card per access.
 * 3. The steps of that access, ending with "Probar" (the fingerprint is confirmed in the flow).
 * 4. "Listo": the accesses of the server, "Añadir otro acceso" or "Finalizar", and "Crear una
 *    tarea de copia".
 *
 * Saving: an access is saved when its last step is accepted ("Guardar acceso"; the first one
 * registers the server, since a server needs at least one access), and before a test when the
 * backend only tests what is saved. Closing never loses what is saved and asks before dropping
 * what is not. The same wizard edits a server ("Editar"), adds an access ("Añadir acceso") and
 * changes one (its steps, filled in).
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import { ArrowLeft, ArrowRight, Check, CircleAlert, Save, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, smooth, spring } from '@/design-system/motion';
import { Button, ConfirmDialog, IconButton } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTasksUi } from '@/features/tasks/store';
import type { ServerDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useCapabilities, useRegisterServer, useServers, useSetServerAppearance, useUpdateServer } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { draftToAppearance, sameDraft, type AppearanceDraft } from '../model/appearance';
import { isDatabase, lenderOf, loginLender, toServerInput, usesSftpLogin, withTrustedKey, type AccessForm, type FormAccessKind, type HostKeySubject } from '../model/form';
import { hasErrors, validateServerForm, type AccessIssues } from '../model/validation';
import { AccessProbe } from './AccessProbe';
import {
  accessSteps,
  afterSave,
  derivesSftp,
  draftFromServer,
  editAccess,
  editsSaved,
  effective,
  emptyDraft,
  firstInvalidStep,
  formOf,
  savedSftp,
  setTunnelMode,
  sftpFromTunnel,
  sftpLoginFor,
  startAccess,
  stepIssues,
  stepsOf,
  touchedBy,
  validate,
  type AccessStepId,
  type StepId,
  type WizardChoice,
  type WizardDraft,
} from './model/flow';
import { StepAccess } from './steps/StepAccess';
import { StepDone } from './steps/StepDone';
import { StepKind } from './steps/StepKind';
import { StepServer } from './steps/StepServer';
import { WizardRail, type RailItem } from './WizardRail';

/** Where the wizard opens. */
export type WizardStart = { at: 'server'; appearance?: boolean } | { at: 'kind' } | { at: 'access'; kind: FormAccessKind };

export interface ServerWizardProps {
  /** The server to edit or add accesses to; a new one when undefined. */
  server?: ServerDto;
  start: WizardStart;
  /** A new server is ready (the task wizard selects it). */
  onCreated?: (serverId: string) => void;
  onClose: () => void;
}

const ACCESS_STEPS = new Set<StepId>(['connection', 'security', 'reach', 'ssh', 'jump', 'database', 'folder', 'test']);
const isAccessStep = (s: StepId): s is AccessStepId => ACCESS_STEPS.has(s);

/** What "dirty" compares with the last saved state. */
const snapshotOf = (d: WizardDraft) => JSON.stringify(d);

export function ServerWizard({ server, start, onCreated, onClose }: ServerWizardProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const caps = useCapabilities();
  const servers = useServers();
  const register = useRegisterServer();
  const update = useUpdateServer();
  const setAppearance = useSetServerAppearance();
  const toast = useToasts((s) => s.push);

  const initial = useMemo<{ draft: WizardDraft; step: StepId }>(() => {
    const base = server ? draftFromServer(server) : emptyDraft();
    if (start.at === 'access') {
      const d = editAccess(base, start.kind);
      return { draft: d, step: d.current ? (accessSteps(d.current)[0] ?? 'kind') : 'kind' };
    }
    return { draft: base, step: start.at };
    // The wizard opens once with its request.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [draft, setDraft] = useState<WizardDraft>(initial.draft);
  const [step, setStep] = useState<StepId>(initial.step);
  const [direction, setDirection] = useState(1);
  const [savedId, setSavedId] = useState<string | undefined>(server?.id);
  const [snapshot, setSnapshot] = useState(() => snapshotOf(initial.draft));
  const [savedAppearance, setSavedAppearance] = useState<AppearanceDraft>(initial.draft.appearance);
  const [attempted, setAttempted] = useState<ReadonlySet<StepId>>(new Set());
  const [touched, setTouched] = useState<ReadonlySet<keyof AccessIssues>>(new Set());
  const [tested, setTested] = useState(false);
  /** Unsaved accesses the user left for another card: choosing it again resumes them. */
  const [stash, setStash] = useState<Partial<Record<FormAccessKind, WizardDraft>>>({});
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const [removing, setRemoving] = useState<FormAccessKind | null>(null);
  const [busy, setBusy] = useState(false);
  // `isPending` only disables the buttons after a re-render: a double click would save twice.
  const saving = useRef(false);

  const existing = useMemo(() => servers.data ?? [], [servers.data]);
  const errors = useMemo(() => validate(draft, existing, savedId), [draft, existing, savedId]);
  const steps = stepsOf(draft);
  const index = Math.max(0, steps.indexOf(step));
  const issues = stepIssues(step, draft, errors);
  const dirty = snapshotOf(draft) !== snapshot;
  const name = draft.server.name.trim();
  const savesFirst = !caps.testUnsavedAccess;

  const goto = (next: StepId) => {
    const from = steps.indexOf(step);
    const to = steps.indexOf(next);
    setDirection(to >= from ? 1 : -1);
    setStep(next);
  };

  const fail = (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });

  /**
   * A save point: writes the server with the accesses of `scope` (see `effective`), its
   * appearance if it changed, and makes that the new saved state. Resolves with the server id,
   * or `null` (invalid, or the backend refused).
   */
  const persist = async (scope: 'saved' | 'ssh' | 'all', keepCurrent: boolean): Promise<string | null> => {
    if (saving.current) return null;
    const written = effective(draft, scope);
    if (written.accesses.length === 0) return null;
    const form = formOf(draft, written.accesses);
    const check = validateServerForm(form, existing, 'edit', savedId);
    if (hasErrors(check)) {
      const bad = firstInvalidStep(draft, errors, step);
      if (bad) {
        setAttempted((prev) => new Set(prev).add(bad));
        goto(bad);
      } else setAttempted((prev) => new Set(prev).add(step));
      return null;
    }
    saving.current = true;
    setBusy(true);
    try {
      const input = toServerInput(form);
      let id = savedId;
      if (id) await update.mutateAsync({ serverId: id, input });
      else {
        id = await register.mutateAsync(input);
        setSavedId(id);
      }
      if (!sameDraft(draft.appearance, savedAppearance)) {
        await setAppearance.mutateAsync({ serverId: id, appearance: draftToAppearance(draft.appearance) });
        setSavedAppearance(draft.appearance);
      }
      const next = afterSave(draft, written, keepCurrent);
      setDraft(next);
      // The access being configured is not "saved" for the discard question until it is accepted.
      setSnapshot(snapshotOf(keepCurrent ? { ...next, current: null } : next));
      return id;
    } catch (e) {
      fail(e);
      return null;
    } finally {
      saving.current = false;
      setBusy(false);
    }
  };

  // --- Changes ---------------------------------------------------------------------------------

  const patchCurrent = (patch: Partial<AccessForm>) => {
    const prev = draft.current;
    if (!prev) return;
    const keys = touchedBy(prev, patch);
    if (keys.length > 0) setTouched((s) => new Set([...s, ...keys]));
    setTested(false);
    setDraft((d) => (d.current ? { ...d, current: { ...d.current, ...patch } } : d));
  };

  const choose = (choice: WizardChoice) => {
    const kind = choice === 'sqlite' ? null : choice;
    // Leaving an unsaved access for another one keeps it for later.
    if (draft.current && !editsSaved(draft) && draft.current.kind !== kind) {
      const left = draft;
      setStash((s) => ({ ...s, [left.current?.kind ?? 'sftp']: left }));
    }
    const resumed = kind && draft.current?.kind !== kind ? stash[kind] : undefined;
    const next = draft.current?.kind === kind && kind ? draft : resumed ? { ...draft, current: resumed.current, tunnelAsSftp: resumed.tunnelAsSftp, sqlite: false } : startAccess(draft, choice);
    setDraft(next);
    setTouched(new Set());
    setTested(false);
    const first = next.current ? accessSteps(next.current)[0] : undefined;
    if (first) {
      setDirection(1);
      setStep(first);
    }
  };

  const trusted = (fingerprint: string, ssh: boolean, subject: HostKeySubject | undefined) =>
    setDraft((d) => {
      const a = d.current;
      if (!a) return d;
      // A database reached directly pins its TLS certificate; through a tunnel, the key is the
      // SSH host's: the SFTP's when the tunnel is (or becomes) the SFTP access.
      const certificate = subject === 'certificate';
      const sftpKey = !certificate && (ssh || (isDatabase(a.kind) && (usesSftpLogin(a.tunnel) || derivesSftp(d))));
      if (sftpKey) {
        if (savedSftp(d)) return { ...d, saved: d.saved.map((x) => (x.kind === 'sftp' ? { ...x, hostKey: fingerprint } : x)) };
        return { ...d, current: { ...a, tunnel: { ...a.tunnel, hostKey: fingerprint } } };
      }
      const patch = withTrustedKey(a, fingerprint, subject);
      return {
        ...d,
        current: { ...a, ...patch },
        saved: d.saved.map((x) => (x.kind === a.kind ? { ...x, ...patch } : x)),
      };
    });

  // --- Navigation ------------------------------------------------------------------------------

  const commitAccess = async () => {
    const kind = draft.current?.kind;
    if (!kind) return;
    const id = await persist('all', false);
    if (!id) return;
    setTouched(new Set());
    setStash((s) => {
      const rest = { ...s };
      delete rest[kind];
      return rest;
    });
    toast({ tone: 'ok', text: t('serverWizard.toast.accessSaved', { kind: t(`access.${kind}`), name }) });
    setDirection(1);
    setStep('done');
  };

  const formRef = useRef<HTMLFormElement>(null);
  /** The step cannot go on: show its errors and take the user to the first one. */
  const showIssues = () => {
    setAttempted((prev) => new Set(prev).add(step));
    requestAnimationFrame(() => formRef.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus());
  };

  const next = () => {
    if (busy) return;
    if (issues.length > 0) {
      showIssues();
      return;
    }
    if (step === 'server') {
      goto(draft.current ? (accessSteps(draft.current)[0] ?? 'kind') : draft.saved.length > 0 && start.at !== 'kind' ? 'done' : 'kind');
      return;
    }
    if (step === 'test') {
      void commitAccess();
      return;
    }
    if (step === 'done') {
      void finish(false);
      return;
    }
    const n = steps[index + 1];
    if (n && n !== 'done') goto(n);
  };

  const back = () => {
    const p = steps[index - 1];
    if (p) goto(p);
  };

  const finish = async (createTask: boolean) => {
    let id = savedId;
    if (dirty || !id) {
      const saved = await persist('saved', false);
      if (!saved) return;
      id = saved;
    }
    const created = !server;
    onClose();
    if (onCreated && created) {
      onCreated(id);
      return;
    }
    const openTask = () => {
      const local = draft.saved.find((a) => a.kind === 'local');
      const files = draft.saved.some((a) => a.kind === 'sftp' || a.kind === 'ftp');
      const folder = local?.folder.trim();
      const ui = useTasksUi.getState();
      if (local && folder && !files) ui.openCreateFromFolder(id, { path: folder, ...(local.folderVolume ? { volume: local.folderVolume } : {}) });
      else ui.openCreate(id);
    };
    if (createTask) {
      openTask();
      return;
    }
    toast({
      tone: 'ok',
      text: created ? t('serverWizard.toast.created', { name }) : t('serverWizard.toast.saved', { name }),
      action: { label: t('serverWizard.toast.createTask'), run: openTask },
      ttlMs: 10_000,
    });
  };

  const remove = async (kind: FormAccessKind) => {
    setRemoving(null);
    const before = draft;
    const next = { ...draft, saved: draft.saved.filter((a) => a.kind !== kind) };
    const form = formOf(next, next.saved);
    if (!savedId || next.saved.length === 0) return;
    try {
      setBusy(true);
      await update.mutateAsync({ serverId: savedId, input: toServerInput(form) });
      setDraft(next);
      setSnapshot(snapshotOf(next));
      toast({ tone: 'ok', text: t('serverWizard.done.removed', { kind: t(`access.${kind}`) }) });
    } catch (e) {
      setDraft(before);
      fail(e);
    } finally {
      setBusy(false);
    }
  };

  const requestClose = () => (dirty ? setConfirmDiscard(true) : onClose());

  // --- Rail ------------------------------------------------------------------------------------

  const valid = new Set(steps.filter((s) => stepIssues(s, draft, errors).length === 0));
  const reachable = new Set<StepId>();
  for (const [i, s] of steps.entries()) {
    const before = steps.slice(0, i).every((p) => valid.has(p));
    if (s === 'done') {
      if (!draft.current && draft.saved.length > 0) reachable.add(s);
    } else if (s === 'kind') {
      if (valid.has('server')) reachable.add(s);
    } else if (i <= index || before) reachable.add(s);
  }
  const kindLabel = draft.current ? t(`serverWizard.kind.choices.${draft.sqlite ? 'sqlite' : draft.current.kind}`) : undefined;
  const railItems: RailItem[] = steps.map((s) => ({
    id: s,
    label: isAccessStep(s) ? t(`serverWizard.steps.${s}`) : s === 'kind' && kindLabel ? kindLabel : t(`serverWizard.steps.${s}`),
    nested: isAccessStep(s),
    ...(s === 'server'
      ? { hint: name || t('serverWizard.stepHints.server') }
      : s === 'kind'
        ? { hint: t('serverWizard.stepHints.kind') }
        : s === 'done'
          ? // While an access is configured (the step above already names it), the end is not the
            // accesses saved on the way, like the SFTP login a tunnel created.
            { hint: !draft.current && draft.saved.length > 0 ? draft.saved.map((a) => t(`access.${a.kind}`)).join(' · ') : t('serverWizard.stepHints.done') }
          : {}),
  }));

  // --- Probes ----------------------------------------------------------------------------------

  const current = draft.current;
  const eff = effective(draft, 'all');
  const effForm = formOf(draft, eff.accesses);
  // The access it borrows the login from, and the one it could borrow (SDD §6.2).
  const lender = current ? lenderOf(effForm, current) : null;
  const borrowed = current && current.loginFrom && lender?.kind === current.loginFrom ? lender : null;
  const shareable = current ? (current.loginFrom ? lender : loginLender(effForm, current.kind)) : null;
  // Only a tunnel borrows the SFTP login (the test of an unsaved access needs it).
  const sftpLogin = current && isDatabase(current.kind) && current.tunnel.mode !== 'none' ? sftpLoginFor(draft) : undefined;
  const prepare = async (scope: 'ssh' | 'all'): Promise<string | undefined | null> => (savesFirst ? persist(scope, true) : savedId);

  const probe = current && eff.current && (
    <AccessProbe
      key={`full-${current.kind}`}
      access={eff.current}
      lender={lender}
      host={draft.server.host}
      serverName={draft.server.name}
      {...(sftpLogin ? { sftp: sftpLogin } : {})}
      savesFirst={savesFirst}
      prepare={() => prepare('all')}
      disabled={busy}
      onResult={setTested}
      onTrusted={(fp, subject) => trusted(fp, false, subject)}
    />
  );

  let sshProbe: ReactNode = null;
  if (current && isDatabase(current.kind) && current.tunnel.mode !== 'none') {
    const sftp = savedSftp(draft);
    if (current.tunnel.mode === 'server' && current.tunnel.useSftp && sftp) {
      sshProbe = (
        <AccessProbe key="ssh-saved" access={sftp} lender={null} host={draft.server.host} serverName={draft.server.name} ssh savesFirst={false} prepare={async () => savedId} disabled={busy} onTrusted={(fp, subject) => trusted(fp, true, subject)} />
      );
    } else if (derivesSftp(draft)) {
      const ready = stepIssues('ssh', draft, errors).length === 0;
      sshProbe = (
        <AccessProbe
          key="ssh-derived"
          access={sftpFromTunnel(current.tunnel)}
          lender={null}
          host={draft.server.host}
          serverName={draft.server.name}
          ssh
          savesFirst={savesFirst}
          prepare={() => prepare('ssh')}
          disabled={busy || !ready}
          onTrusted={(fp, subject) => trusted(fp, true, subject)}
        />
      );
    } else if (!savesFirst) {
      sshProbe = (
        <AccessProbe
          key="ssh-tunnel"
          access={eff.current ?? current}
          lender={lender}
          host={draft.server.host}
          serverName={draft.server.name}
          {...(sftpLogin ? { sftp: sftpLogin } : {})}
          tunnelOnly
          savesFirst={false}
          prepare={async () => savedId}
          disabled={busy}
          onTrusted={(fp, subject) => trusted(fp, false, subject)}
        />
      );
    }
  }

  // --- Render ----------------------------------------------------------------------------------

  const slide = {
    enter: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * 48 }),
    center: { opacity: 1, x: 0 },
    exit: (d: number) => (reduced ? { opacity: 0 } : { opacity: 0, x: d * -48 }),
  };
  const title = !server ? t('serverWizard.createTitle') : start.at === 'server' ? t('serverWizard.editTitle', { name: server.name }) : t('serverWizard.addTitle', { name: server.name });
  const stepTitle = railItems[index]?.label ?? '';
  const showError = (key: keyof AccessIssues, text: string) => ((attempted.has(step) || touched.has(key)) && issues.some((i) => i.field === key) ? text : null);
  const issueText = issues[0] ? (issues[0].field === 'name' ? t('serverWizard.issues.name') : issues[0].field === 'host' ? t('serverWizard.issues.host') : t('serverWizard.issues.access')) : null;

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
          <RadixDialog.Content
            asChild
            forceMount
            aria-describedby={undefined}
            onPointerDownOutside={(e) => e.preventDefault()}
            // The step title takes the focus (StepTitle), not the first button of the rail.
            onOpenAutoFocus={(e) => e.preventDefault()}
          >
            <motion.div
              className="pointer-events-auto flex h-[min(780px,calc(100vh-40px))] w-[min(1120px,calc(100vw-40px))] overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none"
              initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97, y: 12 }}
              animate={{ opacity: 1, scale: 1, y: 0 }}
              exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 6 }}
              transition={reduced ? reducedPreset : spring.soft}
              data-testid="server-wizard"
            >
              <aside className="flex w-[248px] shrink-0 flex-col border-r border-border-1 bg-bg-0/40 px-5 py-6">
                <RadixDialog.Title className="text-lg font-semibold tracking-[-0.02em]">{title}</RadixDialog.Title>
                <p className="num mt-1 text-xs text-fg-3" aria-hidden>
                  {t('serverWizard.stepOf', { n: index + 1, total: steps.length })}
                </p>
                <p className="sr-only" aria-live="polite">
                  {t('serverWizard.stepAnnounce', { n: index + 1, total: steps.length, title: stepTitle })}
                </p>
                <div className="mt-7 min-h-0 flex-1 overflow-y-auto">
                  <WizardRail items={railItems} current={step} done={valid} reachable={reachable} onSelect={goto} />
                </div>
                <p className="mt-4 text-xs leading-relaxed text-fg-3">{t('serverWizard.keychain')}</p>
              </aside>
              <div className="flex min-w-0 flex-1 flex-col">
                <div className="flex justify-end px-4 pt-3">
                  <IconButton label={t('serverWizard.close')} icon={<X size={16} />} onClick={requestClose} tooltip={false} />
                </div>
                <form
                  ref={formRef}
                  className="relative min-h-0 flex-1 overflow-hidden"
                  noValidate
                  onSubmit={(e) => {
                    e.preventDefault();
                    next();
                  }}
                >
                  <AnimatePresence mode="wait" initial={false} custom={direction}>
                    <motion.div
                      key={step === 'kind' || step === 'server' || step === 'done' ? step : `${current?.kind}-${step}`}
                      custom={direction}
                      variants={slide}
                      initial="enter"
                      animate="center"
                      exit="exit"
                      transition={reduced ? reducedPreset : smooth}
                      className="absolute inset-0 overflow-y-auto overscroll-contain px-9 pt-1 pb-8"
                    >
                      {step === 'server' && (
                        <StepServer
                          draft={draft}
                          errors={errors}
                          attempted={attempted.has('server')}
                          onServer={(patch) => setDraft((d) => ({ ...d, server: { ...d.server, ...patch } }))}
                          onAppearance={(appearance) => setDraft((d) => ({ ...d, appearance }))}
                          showAppearance={start.at === 'server' && start.appearance === true}
                          {...(savedId ? { savedId } : {})}
                        />
                      )}
                      {step === 'kind' && <StepKind draft={draft} onChoose={choose} />}
                      {isAccessStep(step) && current && (
                        <StepAccess
                          step={step}
                          draft={draft}
                          access={current}
                          err={showError}
                          onChange={patchCurrent}
                          onTunnelMode={(mode) => {
                            setTested(false);
                            setDraft((d) => setTunnelMode(d, mode));
                          }}
                          onTunnelAsSftp={(tunnelAsSftp) => setDraft((d) => ({ ...d, tunnelAsSftp }))}
                          lender={shareable}
                          borrowed={borrowed}
                          sshProbe={sshProbe}
                          probe={probe}
                          tested={tested}
                        />
                      )}
                      {step === 'done' && (
                        <StepDone
                          draft={draft}
                          onEdit={(kind) => choose(kind)}
                          onRemove={setRemoving}
                          onAdd={() => goto('kind')}
                          {...(onCreated && !server ? {} : { onCreateTask: () => void finish(true) })}
                        />
                      )}
                    </motion.div>
                  </AnimatePresence>
                  {/* Enter in a field goes on. */}
                  <button type="submit" hidden aria-hidden tabIndex={-1} />
                </form>
                <footer className="flex shrink-0 items-center gap-3 border-t border-border-1 px-9 py-4">
                  <AnimatePresence mode="wait" initial={false}>
                    {attempted.has(step) && issueText && (
                      <motion.p
                        key={issueText}
                        role="alert"
                        initial={{ opacity: 0, y: reduced ? 0 : 3 }}
                        animate={{ opacity: 1, y: 0 }}
                        exit={{ opacity: 0 }}
                        transition={reduced ? reducedPreset : quick}
                        className="flex min-w-0 items-center gap-2 text-sm text-err"
                      >
                        <CircleAlert size={15} className="shrink-0" aria-hidden />
                        <span className="truncate">{issueText}</span>
                      </motion.p>
                    )}
                  </AnimatePresence>
                  <div className="ml-auto flex items-center gap-2">
                    {index > 0 && step !== 'done' && (
                      <Button variant="ghost" icon={<ArrowLeft size={14} aria-hidden />} onClick={back}>
                        {t('serverWizard.back')}
                      </Button>
                    )}
                    {step === 'kind' ? (
                      current ? (
                        <Button variant="primary" onClick={() => goto(accessSteps(current)[0] ?? 'kind')}>
                          {t('serverWizard.next')}
                          <ArrowRight size={14} aria-hidden />
                        </Button>
                      ) : draft.saved.length > 0 ? (
                        <Button onClick={() => goto('done')}>{t('serverWizard.steps.done')}</Button>
                      ) : null
                    ) : step === 'test' ? (
                      <Button variant={tested ? 'primary' : 'secondary'} icon={<Save size={14} aria-hidden />} disabled={busy} onClick={next}>
                        {tested ? t('serverWizard.saveAccess') : t('serverWizard.saveAccessUntested')}
                      </Button>
                    ) : step === 'done' ? (
                      <Button variant="primary" icon={<Check size={14} aria-hidden />} disabled={busy || draft.saved.length === 0} onClick={next}>
                        {server && start.at === 'server' ? t('serverWizard.saveAndClose') : t('serverWizard.finish')}
                      </Button>
                    ) : (
                      <>
                        {/* Editing a server: its own fields can be saved right here. */}
                        {step === 'server' && server && draft.saved.length > 0 && (
                          <Button
                            icon={<Check size={14} aria-hidden />}
                            disabled={busy}
                            onClick={() => (issues.length > 0 ? showIssues() : void finish(false))}
                          >
                            {t('serverWizard.saveAndClose')}
                          </Button>
                        )}
                        <Button variant="primary" disabled={busy} onClick={next}>
                          {t('serverWizard.next')}
                          <ArrowRight size={14} aria-hidden />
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
        title={t('serverWizard.discard.title')}
        confirmLabel={t('serverWizard.discard.confirm')}
        onConfirm={() => {
          setConfirmDiscard(false);
          onClose();
        }}
      >
        {savedId ? t('serverWizard.discard.bodySaved', { name: name || server?.name }) : t('serverWizard.discard.body')}
      </ConfirmDialog>
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(o) => !o && setRemoving(null)}
        title={t('serverWizard.done.removeTitle', { kind: removing ? t(`access.${removing}`) : '' })}
        confirmLabel={t('serverWizard.done.remove')}
        pending={busy}
        onConfirm={() => removing && void remove(removing)}
      >
        {t('serverWizard.done.removeBody', { name })}
      </ConfirmDialog>
    </RadixDialog.Root>
  );
}
