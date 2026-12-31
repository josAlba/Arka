/**
 * The wizard of a new destination (SDD §14.4 Destinos): Tipo (the mounted volumes already
 * detected, with their file system and space; or a server) → Ubicación y acceso (a folder of
 * the volume, the SFTP/FTP access, or an S3 bucket (with the presets of each provider) or a
 * WebDAV collection, and "Probar" with the handshake and the quick speed measure) → Cifrado (opt-in: password twice, strength, recovery sheet, SDD §16.1) → Resumen
 * (the padlock closes when it encrypts).
 */
import { ArrowLeft, ArrowRight, Check, CircleAlert, FolderOpen, Lock, LockOpen, PlugZap } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useId, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth } from '@/design-system/motion';
import { Badge, Button, Checkbox, ConfirmDialog, Dialog, INPUT_CLASS, NumberField, Segmented, TextInput } from '@/design-system/primitives';
import { useStepTitleFocus } from '@/design-system/useStepTitleFocus';
import { FormField } from './FormField';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { DestinationQuotaDto, VolumeDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes, formatThroughput } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import {
  useAddDestination,
  useBrowseDestination,
  useEnableEncryption,
  useRecoverySheet,
  useSetDestinationQuota,
  useTestDestination,
  useVolumes,
} from '@/lib/ipc-destinations';
import { SshAuthFields } from '@/features/servers/components/AccessParts';
import { ftpPortFor } from '@/features/servers/model/form';
import { ServerAccessPicker } from './ServerAccessPicker';
import { EncryptionForm } from './EncryptionForm';
import { encryptionIssue, NO_ENCRYPTION, type EncryptionDraft } from '../model/crypto';
import { LockGlyph } from './LockGlyph';
import { HandshakeStrip, type HandshakeState } from '@/features/servers/components/HandshakeStrip';
import { TofuDialog } from '@/features/servers/components/TofuDialog';
import type { HostKeyDto } from '@/lib/contracts';
import { presentedHostKey } from '../model/destinations';
import { useToasts } from '@/shell/toasts';
import { useDestinationsUi } from '../store';
import { DestinationIcon } from './DestinationIcon';
import { QuotaEditor } from './QuotaEditor';
import { EMPTY, formIssues, formToDraft, withProvider, withRegion, type Form } from '../model/wizardForm';
import { describeCloud, PRESETS, PROVIDER_NAMES, S3_PROVIDERS, forcesPathStyle } from '../model/cloud';

const STEPS = ['type', 'location', 'encryption', 'summary'] as const;
type Step = (typeof STEPS)[number];

/** `/a/b/c` → `/a/b`; the root stays `/`. */
function parentOfRemotePath(path: string): string {
  const clean = path.replace(/\/+$/, '');
  const cut = clean.lastIndexOf('/');
  return cut <= 0 ? '/' : clean.slice(0, cut);
}
export function DestinationWizard() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const open = useDestinationsUi((s) => s.wizardOpen);
  const preset = useDestinationsUi((s) => s.wizardVolume);
  const close = useDestinationsUi((s) => s.closeWizard);
  const openDetail = useDestinationsUi((s) => s.openDetail);
  const volumes = useVolumes(open ? 4_000 : 0);
  const add = useAddDestination();
  const setQuota = useSetDestinationQuota();
  /** "Limitar el espacio que usa Arka aquí" (SDD §6.11.3), set right after adding it. */
  const [quota, setQuotaDraft] = useState<DestinationQuotaDto | null>(null);
  const test = useTestDestination();
  const toast = useToasts((s) => s.push);
  const [step, setStep] = useState<Step>('type');
  const [form, setForm] = useState<Form>(EMPTY);
  const [handshake, setHandshake] = useState<HandshakeState>('idle');
  const [testText, setTestText] = useState<string | null>(null);
  const [browsing, setBrowsing] = useState(false);
  /** Folder being browsed on a remote server (`''`: the login folder). */
  const [remoteBrowsePath, setRemoteBrowsePath] = useState('');
  const [attempted, setAttempted] = useState(false);
  /** The key the last test presented and the user has not confirmed yet (TOFU). */
  const [presented, setPresented] = useState<HostKeyDto | null>(null);
  const [tofuOpen, setTofuOpen] = useState(false);
  /** The *Cifrado* step (SDD §16.1): off by default. */
  const [encryption, setEncryption] = useState<EncryptionDraft>(NO_ENCRYPTION);
  const [dirty, setDirty] = useState(false);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const sheet = useRecoverySheet(open && encryption.on);
  const enable = useEnableEncryption();

  const updateForm = (updater: (f: Form) => Form) => {
    setDirty(true);
    setForm(updater);
  };
  const changeEncryption = (next: EncryptionDraft) => {
    setDirty(true);
    setEncryption(next);
  };
  const changeQuota = (next: DestinationQuotaDto | null) => {
    setDirty(true);
    setQuotaDraft(next);
  };
  const pick = (v: VolumeDto, markDirty = true) => {
    if (markDirty) setDirty(true);
    setForm((f) => ({ ...f, choice: { kind: 'volume', uuid: v.uuid }, kind: v.suggestedKind, name: f.name || v.name }));
  };

  // Reset on open; the ghost node of the schematic opens it with its volume chosen
  // (state adjusted while rendering, not in an effect).
  const [session, setSession] = useState<{ open: boolean; preset: string | null }>({ open: false, preset: null });
  if (session.open !== open) {
    setSession({ open, preset: null });
    if (open) {
      setStep('type');
      setHandshake('idle');
      setTestText(null);
      setBrowsing(false);
      setRemoteBrowsePath('');
      setAttempted(false);
      setPresented(null);
      setForm(EMPTY);
      setQuotaDraft(null);
      setEncryption(NO_ENCRYPTION);
      setDirty(false);
      setConfirmDiscard(false);
    }
  } else if (open && preset && session.preset !== preset) {
    const v = volumes.data?.find((x) => x.uuid === preset);
    if (v) {
      setSession({ open, preset });
      pick(v, false);
      setStep('location');
    }
  }

  const draft = formToDraft(form);
  const hostKeyPending = presented !== null && form.hostKey !== presented.fingerprint;
  const issues = [...formIssues(form), ...(hostKeyPending ? (['hostKeyUnconfirmed'] as const) : [])];
  /** The message of `issue` once the user tried to go on (cloud fields). */
  const issueOf = (issue: (typeof issues)[number]) => (attempted && issues.includes(issue) ? t(`wizard.issues.${issue}`) : null);
  const volume = form.choice?.kind === 'volume' ? volumes.data?.find((v) => v.uuid === (form.choice as { uuid: string }).uuid) : undefined;
  const browse = useBrowseDestination(
    browsing && draft ? { draft: { kind: draft.kind, location: draft.location.type === 'volume' ? { ...draft.location, root: '' } : draft.location } } : null,
    form.choice?.kind === 'volume' ? '' : remoteBrowsePath,
  );
  const index = STEPS.indexOf(step);
  const candidates = useMemo(() => (volumes.data ?? []).filter((v) => !v.isSystem), [volumes.data]);

  const go = (to: Step) => setStep(to);
  const next = () => {
    if (step === 'type' && !form.choice) {
      setAttempted(true);
      return;
    }
    if (step === 'location' && issues.length > 0) {
      setAttempted(true);
      return;
    }
    // A remote destination confirms its key (and its credentials) before going on: "Probar"
    // runs by itself the first time, so the fingerprint is mandatory without an extra click.
    if (step === 'location' && remote && handshake !== 'ok') {
      setAttempted(false);
      runTest(undefined, () => go('encryption'));
      return;
    }
    if (step === 'encryption' && (encryptionIssue(encryption) !== null || (encryption.on && !sheet.data))) {
      setAttempted(true);
      return;
    }
    setAttempted(false);
    const n = STEPS[index + 1];
    if (n) go(n);
  };

  const runTest = (target = draft, onOk?: () => void) => {
    if (!target) return;
    setHandshake('testing');
    setTestText(null);
    test.mutate(
      { draft: target, measure: true },
      {
        onSuccess: (r) => {
          const key = presentedHostKey(r, form.choice?.kind === 'ftp' ? 'ftp' : 'sftp');
          setPresented(key);
          if (key) {
            // TOFU: show the fingerprint and ask to confirm it, like a server.
            setHandshake('idle');
            setTestText(t('test.hostKeyUnknown'));
            setTofuOpen(true);
            return;
          }
          setHandshake(r.ok ? 'ok' : 'error');
          const cloudDraft = target.location.type === 's3' || (target.location.type === 'webDav' && !r.totalBytes);
          const base = r.ok
            ? cloudDraft
              ? t('test.okCloud', { ms: r.latencyMs ?? 0 })
              : r.latencyMs !== undefined
              ? t('test.okLatency', { ms: r.latencyMs, free: formatBytes(r.freeBytes ?? 0, locale) })
              : t('test.ok', { free: formatBytes(r.freeBytes ?? 0, locale) })
            : t('test.fail', { message: r.message ?? r.code ?? '' });
          // The quick measure (SDD §6.11.1): only shown, it is recorded once it is saved.
          const speed = r.ok && r.speedTier ? ` · ${t('speed.measuredNow', { tier: t(`speed.tier.${r.speedTier}`), rate: formatThroughput(r.writeBps ?? 0, locale) })}` : '';
          setTestText(base + speed);
          if (r.ok && target.location.type === 'remote') {
            // Explore the folders right away, without saving the destination first (the draft
            // and its credentials go with `BrowseDestination`).
            setBrowsing(true);
            setRemoteBrowsePath(form.remoteRoot.trim().startsWith('/') ? form.remoteRoot.trim() : '');
          }
          if (r.ok) onOk?.();
        },
        onError: (e) => {
          setHandshake('error');
          setTestText(t('test.fail', { message: errorText(tr, e) }));
        },
      },
    );
  };

  const submit = () => {
    if (!draft || issues.length > 0) return;
    add.mutate(
      { name: form.name.trim(), draft },
      {
        onSuccess: (id) => {
          toast({ tone: 'ok', text: t('toast.added', { name: form.name.trim() }) });
          if (quota) setQuota.mutate({ id, quota }, { onError: (e) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) }) });
          if (encryption.on && sheet.data) {
            enable.mutate(
              { id, password: encryption.password, recoveryKey: sheet.data.words.join(' '), remember: encryption.remember },
              {
                onSuccess: () => toast({ tone: 'ok', text: t('crypto.enableDone', { name: form.name.trim() }) }),
                onError: (e) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) }),
              },
            );
          }
          close();
          openDetail(id);
        },
        onError: (e) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) }),
      },
    );
  };

  // A different server (or port) needs its key confirmed again; any connection change makes
  // the last "Probar" stale.
  const set = (patch: Partial<Form>) => {
    const connection = ['host', 'port', 'choice', 'user', 'auth', 'password', 'privateKeyPath', 'passphrase', 'security'].some((key) => key in patch);
    if (('host' in patch || 'port' in patch || 'choice' in patch) && !('hostKey' in patch)) {
      patch = { ...patch, hostKey: null };
    }
    if ('choice' in patch) {
      setBrowsing(false);
      setRemoteBrowsePath('');
    }
    updateForm((f) => ({ ...f, ...patch }));
    if (connection) {
      setHandshake('idle');
      setTestText(null);
      setPresented(null);
    }
  };

  const trustKey = () => {
    if (!presented || !draft || draft.location.type !== 'remote') return;
    const fingerprint = presented.fingerprint;
    updateForm((f) => ({ ...f, hostKey: fingerprint }));
    setTofuOpen(false);
    runTest({ ...draft, location: { ...draft.location, hostKey: fingerprint } });
  };
  const remote = form.choice?.kind === 'sftp' || form.choice?.kind === 'ftp';
  const formId = useId();
  const stepTitle = t(`wizard.steps.${step}`);
  const footerIssues: Array<(typeof issues)[number]> = step === 'type' ? (form.choice ? [] : ['volumeRequired']) : issues;
  const requestClose = () => (dirty ? setConfirmDiscard(true) : close());

  return (
    <>
    <Dialog
      open={open}
      onOpenChange={(o) => !o && requestClose()}
      title={t('wizard.title')}
      description={t('wizard.stepOf', { n: index + 1, total: STEPS.length })}
      size="xl"
      modalLock
      footer={
        <div className="flex w-full items-center gap-2" data-testid="destination-wizard-footer">
          {attempted && step !== 'encryption' && footerIssues.length > 0 && (
            <div role="alert" className="flex min-w-0 items-start gap-2 text-sm text-err">
              <CircleAlert size={15} className="mt-0.5 shrink-0" aria-hidden />
              <div className="min-w-0">
                <p className="font-medium">{t('wizard.issuesCount', { count: footerIssues.length })}</p>
                <ul className="mt-1 list-disc space-y-0.5 pl-4">
                  {footerIssues.map((issue) => (
                    <li key={issue}>{t(`wizard.issues.${issue}`)}</li>
                  ))}
                </ul>
              </div>
            </div>
          )}
          <div className="ml-auto flex gap-2">
            {index > 0 && (
              <Button variant="ghost" icon={<ArrowLeft size={14} aria-hidden />} onClick={() => go(STEPS[index - 1] ?? 'type')}>
                {t('wizard.back')}
              </Button>
            )}
            {step !== 'summary' ? (
              <Button variant="primary" type="submit" form={formId}>
                {t('wizard.next')}
                <ArrowRight size={14} aria-hidden />
              </Button>
            ) : (
              <Button variant="primary" icon={<Check size={14} aria-hidden />} disabled={add.isPending || enable.isPending} onClick={submit}>
                {t('wizard.create')}
              </Button>
            )}
          </div>
        </div>
      }
    >
      <form
        noValidate
        id={formId}
        data-testid="destination-wizard"
        onSubmit={(e) => {
          e.preventDefault();
          next();
        }}
      >
        <p className="sr-only" aria-live="polite">
          {t('wizard.stepAnnounce', { n: index + 1, total: STEPS.length, title: stepTitle })}
        </p>
        <ol className="mb-5 flex gap-2" aria-label={t('wizard.title')}>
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
              {t(`wizard.steps.${s}`)}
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
            className="min-h-[340px]"
          >
            {step === 'type' && (
              <div className="flex flex-col gap-5">
                <StepHeading className="text-lg font-semibold">{t('wizard.type.title')}</StepHeading>
                <section>
                  <p className="mb-2 text-xs font-semibold tracking-wide text-fg-3 uppercase">{t('wizard.type.detected')}</p>
                  {candidates.length === 0 ? (
                    <p className="text-sm text-fg-3">{t('wizard.type.detectedEmpty')}</p>
                  ) : (
                    <div className="grid grid-cols-2 gap-2" role="radiogroup" aria-label={t('wizard.type.detected')}>
                      {candidates.map((v) => {
                        const selected = form.choice?.kind === 'volume' && form.choice.uuid === v.uuid;
                        const used = v.destinationId !== undefined;
                        return (
                          <button
                            key={v.uuid}
                            type="button"
                            role="radio"
                            aria-checked={selected}
                            disabled={used || v.readOnly}
                            onClick={() => pick(v)}
                            className={cx(
                              'flex items-start gap-3 rounded-md border p-3 text-left disabled:opacity-50',
                              selected ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
                            )}
                          >
                            <DestinationIcon kind={v.suggestedKind} size={18} className="mt-0.5" />
                            <span className="min-w-0 flex-1">
                              <span className="block truncate font-medium text-fg-1">{v.name}</span>
                              <span className="tnum block text-xs text-fg-3">
                                {v.fileSystem.toUpperCase()} · {t('card.space', { free: formatBytes(v.freeBytes, locale), total: formatBytes(v.totalBytes, locale) })}
                              </span>
                              {used && <span className="block text-xs text-fg-3">{t('wizard.type.used')}</span>}
                              {v.readOnly && <span className="block text-xs text-fg-3">{t('wizard.type.readOnly')}</span>}
                              {v.maxFileBytes !== undefined && !used && (
                                <span className="mt-1 block text-xs text-warn" data-testid="fat32-warning">
                                  {t('wizard.type.fat32')}
                                </span>
                              )}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </section>
                <section>
                  <p className="mb-2 text-xs font-semibold tracking-wide text-fg-3 uppercase">{t('wizard.type.remote')}</p>
                  <div className="grid grid-cols-2 gap-2" role="radiogroup" aria-label={t('wizard.type.remote')}>
                    {(['sftp', 'ftp'] as const).map((k) => (
                      <button
                        key={k}
                        type="button"
                        role="radio"
                        aria-checked={form.choice?.kind === k}
                        onClick={() => set({ choice: { kind: k }, kind: k, port: k === 'sftp' ? 22 : 21 })}
                        className={cx(
                          'flex items-start gap-3 rounded-md border p-3 text-left',
                          form.choice?.kind === k ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
                        )}
                      >
                        <DestinationIcon kind={k} size={18} className="mt-0.5" />
                        <span>
                          <span className="block font-medium text-fg-1">{t(`wizard.type.${k}`)}</span>
                          <span className="block text-xs text-fg-3">{t(`wizard.type.${k}Hint`)}</span>
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
                <section>
                  <p className="mb-2 text-xs font-semibold tracking-wide text-fg-3 uppercase">{t('wizard.type.cloud')}</p>
                  <div className="grid grid-cols-2 gap-2" role="radiogroup" aria-label={t('wizard.type.cloud')}>
                    {(['s3', 'webDav'] as const).map((k) => (
                      <button
                        key={k}
                        type="button"
                        role="radio"
                        aria-checked={form.choice?.kind === k}
                        onClick={() => set({ choice: { kind: k }, kind: k === 's3' ? 's3Compatible' : 'webDav' })}
                        className={cx(
                          'flex items-start gap-3 rounded-md border p-3 text-left',
                          form.choice?.kind === k ? 'border-info bg-[var(--tint-info)]' : 'border-border-1 hover:border-border-2',
                        )}
                      >
                        <DestinationIcon kind={k === 's3' ? 's3Compatible' : 'webDav'} size={18} className="mt-0.5" />
                        <span>
                          <span className="block font-medium text-fg-1">{t(`wizard.type.${k}`)}</span>
                          <span className="block text-xs text-fg-3">{t(`wizard.type.${k}Hint`)}</span>
                        </span>
                      </button>
                    ))}
                  </div>
                </section>
              </div>
            )}

            {step === 'location' && (
              <div className="grid grid-cols-2 gap-x-6 gap-y-4">
                <StepHeading className="col-span-2 text-lg font-semibold">{t('wizard.location.title')}</StepHeading>
                <FormField label={t('wizard.location.name')} error={attempted && !form.name.trim() ? t('wizard.issues.nameRequired') : null}>
                  <TextInput value={form.name} onChange={(e) => set({ name: e.target.value })} />
                </FormField>
                {form.choice?.kind === 'volume' && (
                  <>
                    <FormField label={t('wizard.location.volumeKind')}>
                      <Segmented
                        label={t('wizard.location.volumeKind')}
                        value={form.kind}
                        onChange={(kind) => set({ kind })}
                        options={(['externalDisk', 'usbStick', 'networkShare'] as const).map((k) => ({ value: k, label: t(`kind.${k}`) }))}
                      />
                    </FormField>
                    <FormField label={t('wizard.location.folder')} hint={t('wizard.location.folderHint')} className="col-span-2">
                      <div className="flex gap-2">
                        <TextInput mono value={form.root} onChange={(e) => set({ root: e.target.value })} leading={<span className="text-fg-3">{volume?.mountPoint ?? ''}/</span>} />
                        <Button icon={<FolderOpen size={14} aria-hidden />} onClick={() => setBrowsing((b) => !b)}>
                          {t('wizard.location.browse')}
                        </Button>
                      </div>
                    </FormField>
                    {browsing && (
                      <ul className="col-span-2 flex flex-wrap gap-2" aria-label={t('wizard.location.browse')}>
                        {(browse.data?.entries ?? []).filter((e) => e.isDir).map((e) => (
                          <li key={e.path}>
                            <button
                              type="button"
                              className="flex items-center gap-1.5 rounded-md border border-border-1 px-2.5 py-1 text-sm hover:border-border-2"
                              onClick={() => {
                                set({ root: e.path });
                                setBrowsing(false);
                              }}
                            >
                              <FolderOpen size={13} aria-hidden />
                              {e.name}
                              {e.isRepository && <Badge tone="info">{t('wizard.location.repository')}</Badge>}
                            </button>
                          </li>
                        ))}
                      </ul>
                    )}
                  </>
                )}
                {remote && (
                  <>
                    {form.choice?.kind === 'sftp' && (
                      <ServerAccessPicker
                        className="col-span-2"
                        onPick={(server, access) =>
                          set({
                            host: server.host,
                            port: access.port,
                            user: access.user,
                            auth: access.auth,
                            privateKeyPath: access.privateKeyPath ?? (access.auth === 'key' ? '~/.ssh/id_ed25519' : ''),
                            passphrase: '',
                            password: '',
                            hostKey: access.hostKey ?? null,
                          })
                        }
                      />
                    )}
                    <FormField label={t('wizard.location.host')} error={attempted && !form.host.trim() ? t('wizard.issues.hostRequired') : null}>
                      <TextInput value={form.host} onChange={(e) => set({ host: e.target.value })} placeholder="nas.lan" />
                    </FormField>
                    <FormField label={t('wizard.location.port')}>
                      <NumberField label={t('wizard.location.port')} value={form.port} min={1} max={65535} onChange={(port) => set({ port })} />
                    </FormField>
                    <FormField label={t('wizard.location.user')} error={attempted && !form.user.trim() ? t('wizard.issues.userRequired') : null}>
                      <TextInput value={form.user} onChange={(e) => set({ user: e.target.value })} autoComplete="off" />
                    </FormField>
                    {form.choice?.kind === 'sftp' ? (
                      <div className="col-span-2">
                        <SshAuthFields
                          auth={form.auth}
                          password={form.password}
                          privateKeyPath={form.privateKeyPath}
                          passphrase={form.passphrase}
                          kept={false}
                          onChange={(patch) => set(patch)}
                          passwordError={issueOf('passwordRequired')}
                          keyPathError={issueOf('keyPathRequired')}
                        />
                      </div>
                    ) : (
                      <FormField label={t('wizard.location.password')} error={issueOf('passwordRequired')}>
                        <TextInput type="password" value={form.password} onChange={(e) => set({ password: e.target.value })} autoComplete="new-password" />
                      </FormField>
                    )}
                    <FormField
                      label={t('wizard.location.remoteRoot')}
                      hint={t('wizard.location.browseAfterTest')}
                      error={attempted && !form.remoteRoot.trim().startsWith('/') ? t('wizard.issues.rootAbsolute') : null}
                    >
                      <TextInput mono value={form.remoteRoot} onChange={(e) => set({ remoteRoot: e.target.value })} />
                    </FormField>
                    {form.choice?.kind === 'ftp' && (
                      <FormField label={t('wizard.location.security')} hint={form.security === 'plain' ? t('wizard.location.plainWarning') : undefined}>
                        <Segmented
                          label={t('wizard.location.security')}
                          value={form.security}
                          onChange={(security) => set({ security, port: ftpPortFor(security, form.port) })}
                          options={(['explicitTls', 'implicitTls', 'plain'] as const).map((s) => ({ value: s, label: t(`wizard.location.securities.${s}`) }))}
                        />
                      </FormField>
                    )}
                    {browsing && (
                      <div className="col-span-2 flex flex-col gap-2 rounded-md border border-border-1 bg-bg-1 p-3" data-testid="remote-browse">
                        <div className="flex flex-wrap items-center gap-2">
                          <p className="min-w-0 flex-1 truncate text-xs text-fg-2">
                            {t('wizard.location.remoteCurrent', { path: remoteBrowsePath || t('wizard.location.remoteHome') })}
                          </p>
                          <Button size="sm" variant="ghost" onClick={() => setRemoteBrowsePath('')}>
                            {t('wizard.location.remoteHomeButton')}
                          </Button>
                          <Button size="sm" variant="ghost" disabled={!remoteBrowsePath || remoteBrowsePath === '/'} onClick={() => setRemoteBrowsePath(parentOfRemotePath(remoteBrowsePath))}>
                            {t('wizard.location.remoteUp')}
                          </Button>
                          <Button
                            size="sm"
                            onClick={() => {
                              updateForm((f) => ({ ...f, remoteRoot: remoteBrowsePath || '/' }));
                              setDirty(true);
                              setBrowsing(false);
                            }}
                          >
                            {t('wizard.location.useThisFolder')}
                          </Button>
                        </div>
                        {browse.isError ? (
                          <p role="alert" className="text-xs text-err">
                            {t('wizard.location.browseError')}
                          </p>
                        ) : (
                          <ul className="flex flex-wrap gap-2" aria-label={t('wizard.location.remoteFolders')}>
                            {(browse.data?.entries ?? []).filter((e) => e.isDir).map((e) => (
                              <li key={e.path}>
                                <button
                                  type="button"
                                  className="flex items-center gap-1.5 rounded-md border border-border-1 px-2.5 py-1 text-sm hover:border-border-2"
                                  onClick={() => setRemoteBrowsePath(e.path)}
                                >
                                  <FolderOpen size={13} aria-hidden />
                                  {e.name}
                                  {e.isRepository && <Badge tone="info">{t('wizard.location.repository')}</Badge>}
                                </button>
                              </li>
                            ))}
                            {!browse.isPending && (browse.data?.entries ?? []).every((e) => !e.isDir) && (
                              <li className="text-xs text-fg-3">{t('wizard.location.remoteEmpty')}</li>
                            )}
                          </ul>
                        )}
                      </div>
                    )}
                  </>
                )}
                {form.choice?.kind === 's3' && (
                  <>
                    <FormField label={t('wizard.location.provider')} className="col-span-2">
                      <div role="radiogroup" aria-label={t('wizard.location.provider')} className="flex flex-wrap gap-2" data-testid="s3-providers">
                        {S3_PROVIDERS.map((p) => (
                          <button
                            key={p}
                            type="button"
                            role="radio"
                            aria-checked={form.provider === p}
                            onClick={() => updateForm((f) => withProvider(f, p))}
                            className={cx(
                              'rounded-full border px-3 py-1 text-sm',
                              form.provider === p ? 'border-info bg-[var(--tint-info)] text-fg-1' : 'border-border-1 text-fg-2 hover:border-border-2',
                            )}
                          >
                            {p === 'other' ? t('wizard.location.otherProvider') : PROVIDER_NAMES[p]}
                          </button>
                        ))}
                      </div>
                    </FormField>
                    {PRESETS[form.provider].needsAccount && (
                      <FormField label={t('wizard.location.account')} hint={t('wizard.location.accountHint')} error={issueOf('accountRequired')}>
                        <TextInput mono value={form.account} onChange={(e) => updateForm((f) => withRegion(f, { account: e.target.value }))} autoComplete="off" />
                      </FormField>
                    )}
                    <FormField label={t('wizard.location.region')} error={issueOf('regionRequired')}>
                      {PRESETS[form.provider].regions.length > 0 ? (
                        <select
                          value={form.region}
                          onChange={(e) => updateForm((f) => withRegion(f, { region: e.target.value }))}
                          className={cx(INPUT_CLASS, 'num')}
                          aria-label={t('wizard.location.region')}
                        >
                          {PRESETS[form.provider].regions.map((r) => (
                            <option key={r} value={r}>
                              {r}
                            </option>
                          ))}
                        </select>
                      ) : (
                        <TextInput mono value={form.region} onChange={(e) => updateForm((f) => withRegion(f, { region: e.target.value }))} />
                      )}
                    </FormField>
                    <FormField
                      label={t('wizard.location.endpoint')}
                      hint={form.provider === 'aws' ? t('wizard.location.endpointAuto') : t('wizard.location.endpointHint')}
                      error={issueOf('urlRequired') ?? issueOf('urlTls') ?? issueOf('urlInvalid')}
                      className="col-span-2"
                    >
                      <TextInput
                        mono
                        value={form.provider === 'aws' ? `https://s3.${form.region}.amazonaws.com` : form.endpoint}
                        disabled={form.provider === 'aws' || PRESETS[form.provider].endpoint !== undefined}
                        onChange={(e) => set({ endpoint: e.target.value })}
                        placeholder="https://minio.lan:9000"
                      />
                    </FormField>
                    <FormField label={t('wizard.location.bucket')} hint={t('wizard.location.bucketHint')} error={issueOf('bucketRequired') ?? issueOf('bucketInvalid')}>
                      <TextInput mono value={form.bucket} onChange={(e) => set({ bucket: e.target.value })} autoComplete="off" />
                    </FormField>
                    <FormField label={t('wizard.location.prefix')} hint={t('wizard.location.prefixHint')}>
                      <TextInput mono value={form.prefix} onChange={(e) => set({ prefix: e.target.value })} />
                    </FormField>
                    <FormField label={t('wizard.location.accessKey')} error={issueOf('accessKeyRequired')}>
                      <TextInput mono value={form.accessKey} onChange={(e) => set({ accessKey: e.target.value })} autoComplete="off" />
                    </FormField>
                    <FormField label={t('wizard.location.secretKey')} hint={t('wizard.location.secretHint')} error={issueOf('secretRequired')}>
                      <TextInput type="password" value={form.secretKey} onChange={(e) => set({ secretKey: e.target.value })} autoComplete="new-password" />
                    </FormField>
                    <div className="col-span-2 flex items-start gap-2 text-sm">
                      <Checkbox
                        checked={form.pathStyle || forcesPathStyle(form.bucket)}
                        disabled={forcesPathStyle(form.bucket)}
                        onChange={(pathStyle) => set({ pathStyle })}
                        label={t('wizard.location.pathStyle')}
                      />
                      <span>
                        <span className="block text-fg-1">{t('wizard.location.pathStyle')}</span>
                        <span className="block text-xs text-fg-3">{t('wizard.location.pathStyleHint')}</span>
                      </span>
                    </div>
                  </>
                )}
                {form.choice?.kind === 'webDav' && (
                  <>
                    <FormField label={t('wizard.location.url')} hint={t('wizard.location.urlHint')} error={issueOf('urlRequired') ?? issueOf('urlTls') ?? issueOf('urlInvalid')} className="col-span-2">
                      <TextInput mono value={form.url} onChange={(e) => set({ url: e.target.value })} placeholder="https://nube.example.com/remote.php/dav/files/jose" />
                    </FormField>
                    <FormField label={t('wizard.location.user')} error={issueOf('userRequired')}>
                      <TextInput value={form.user} onChange={(e) => set({ user: e.target.value })} autoComplete="off" />
                    </FormField>
                    <FormField label={t('wizard.location.appPassword')} hint={t('wizard.location.secretHint')} error={issueOf('secretRequired')}>
                      <TextInput type="password" value={form.password} onChange={(e) => set({ password: e.target.value })} autoComplete="new-password" />
                    </FormField>
                    <FormField label={t('wizard.location.davRoot')} hint={t('wizard.location.prefixHint')}>
                      <TextInput mono value={form.davRoot} onChange={(e) => set({ davRoot: e.target.value })} />
                    </FormField>
                  </>
                )}
                <div className="col-span-2 flex flex-col gap-2">
                  <div className="flex items-center gap-3">
                    <Button icon={<PlugZap size={14} aria-hidden />} disabled={!draft || test.isPending} onClick={() => runTest()}>
                      {t('wizard.location.test')}
                    </Button>
                    {testText && (
                      <p role="status" className={cx('text-sm', handshake === 'ok' ? 'text-ok' : hostKeyPending ? 'text-warn' : 'text-err')} data-testid="destination-test-result">
                        {testText}
                      </p>
                    )}
                    {hostKeyPending && (
                      <Button size="sm" onClick={() => setTofuOpen(true)} data-testid="destination-hostkey-review">
                        {t('test.reviewHostKey')}
                      </Button>
                    )}
                    {form.hostKey && !hostKeyPending && remote && (
                      <span data-testid="destination-hostkey-trusted">
                        <Badge tone="ok">{t('test.hostKeyTrusted')}</Badge>
                      </span>
                    )}
                  </div>
                  {handshake !== 'idle' && <HandshakeStrip state={handshake} serverName={form.name || form.host || t('wizard.title')} />}
                </div>
              </div>
            )}

            {step === 'encryption' && (
              <div className="flex max-w-[72ch] flex-col gap-4">
                <StepHeading className="flex items-center gap-2 text-lg font-semibold">
                  <Lock size={18} aria-hidden />
                  {t('wizard.encryption.title')}
                </StepHeading>
                <EncryptionForm
                  name={form.name.trim() || t('crypto.sheet.destination')}
                  value={encryption}
                  onChange={changeEncryption}
                  words={sheet.data?.words}
                  attempted={attempted}
                />
              </div>
            )}

            {step === 'summary' && draft && (
              <div className="flex flex-col gap-4">
                <StepHeading className="text-lg font-semibold">{t('wizard.summary.title')}</StepHeading>
                <dl className="grid grid-cols-[160px_1fr] gap-x-4 gap-y-2 text-sm">
                  <dt className="text-fg-3">{t('wizard.summary.name')}</dt>
                  <dd className="font-medium">{form.name}</dd>
                  <dt className="text-fg-3">{t('wizard.summary.kind')}</dt>
                  <dd className="flex items-center gap-2">
                    <DestinationIcon kind={draft.kind} size={15} />
                    {draft.location.type === 's3' && draft.location.provider !== 'other' ? PROVIDER_NAMES[draft.location.provider] : t(`kind.${draft.kind}`)}
                  </dd>
                  <dt className="text-fg-3">{t('wizard.summary.where')}</dt>
                  <dd className="font-mono text-xs">
                    {draft.location.type === 'volume'
                      ? `${volume?.mountPoint ?? ''}/${draft.location.root}`
                      : draft.location.type === 'remote'
                        ? `${draft.location.access.kind}://${draft.location.access.user}@${draft.location.host}:${draft.location.access.port ?? ''}${draft.location.root}`
                        : draft.location.type === 's3' || draft.location.type === 'webDav'
                          ? describeCloud(draft.location)
                          : ''}
                  </dd>
                  <dt className="text-fg-3">{t('wizard.summary.encryption')}</dt>
                  <dd className="flex items-center gap-2" data-testid="summary-encryption" data-encrypted={encryption.on ? 'true' : 'false'}>
                    {encryption.on ? (
                      <span className="text-ok">
                        <LockGlyph open={false} size={18} flash closeIn />
                      </span>
                    ) : (
                      <LockOpen size={15} aria-hidden className="text-fg-3" />
                    )}
                    {encryption.on ? t('crypto.summaryOn') : t('crypto.summaryOff')}
                  </dd>
                </dl>
                <p className="text-sm text-fg-3">{t('wizard.summary.hint')}</p>
                {draft.location.type === 's3' && (
                  <p className="text-sm text-fg-2" data-testid="s3-quota-hint">
                    {t('wizard.location.noFreeSpace')}
                  </p>
                )}
                <QuotaEditor
                  disk={{ usedByArka: 0, ...(volume ? { totalBytes: volume.totalBytes, freeBytes: volume.freeBytes } : {}) }}
                  value={quota}
                  onChange={changeQuota}
                  objectStorage={draft.location.type === 's3'}
                />
              </div>
            )}
          </motion.div>
        </AnimatePresence>
      </form>
    </Dialog>
    <TofuDialog
      open={tofuOpen}
      onOpenChange={setTofuOpen}
      host={form.host.trim()}
      hostKey={presented}
      pending={test.isPending}
      onTrust={trustKey}
      notSent
    />
    <ConfirmDialog
      open={confirmDiscard}
      onOpenChange={setConfirmDiscard}
      title={t('wizard.discard.title')}
      confirmLabel={t('wizard.discard.confirm')}
      onConfirm={() => {
        setConfirmDiscard(false);
        close();
      }}
    >
      {t('wizard.discard.body')}
    </ConfirmDialog>
    </>
  );
}

/** Step title that takes the focus when the step appears (also announces it through the live region). */
function StepHeading({ children, className }: { children: ReactNode; className?: string }) {
  const ref = useStepTitleFocus();
  return (
    <h3 ref={ref} tabIndex={-1} data-step-title className={className}>
      {children}
    </h3>
  );
}
