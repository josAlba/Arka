/**
 * A MySQL, PostgreSQL or MongoDB access as a short series of steps (SDD §14.4): how to reach the database
 * (directly, through this same server or through a bastion), the SSH login with "Probar SSH"
 * (only through a tunnel), the database credentials and TLS, and "Guardar y probar". Each step
 * says in one line why it is there and shows when it is complete; later steps stay visible
 * (progressive disclosure, not a wizard).
 */
import { Check, KeyRound } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, Field, Segmented, Switch, TextInput, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { SftpLoginDto, TlsMode } from '@/lib/contracts';
import { LOOPBACK } from '@/lib/tunnel';
import { dbAccessSteps, type DbStepId } from '../model/dbSteps';
import { shortFingerprint } from '../model/fingerprint';
import { toAccessInput, tunnelOn, usesSftpLogin, withTrustedKey, withTunnelMode, type AccessForm, type TunnelForm, type TunnelMode } from '../model/form';
import type { AccessIssues } from '../model/validation';
import { KeyStatus, PasswordField, PortUserFields, SharedLoginToggle, SshAuthFields } from './AccessParts';
import { AccessTestPanel } from './AccessTestPanel';

const TLS: TlsMode[] = ['disabled', 'preferred', 'required'];
/** The MongoDB tools only know "TLS" or "no TLS". */
const MONGO_TLS: TlsMode[] = ['disabled', 'required'];
const MODES: TunnelMode[] = ['server', 'bastion', 'none'];

export interface DbAccessStepsProps {
  access: AccessForm;
  issues: AccessIssues | undefined;
  showErrors: boolean;
  mode: 'create' | 'edit';
  serverId?: string;
  host: string;
  serverName: string;
  kindLabel: string;
  hasSftp: boolean;
  /** The SFTP login of the form, for a tunnel that borrows it. */
  sftp?: SftpLoginDto;
  onChange: (patch: Partial<AccessForm>) => void;
  onTrusted: (patch: Partial<AccessForm>) => void;
  saveBeforeTest?: () => Promise<string | null>;
  /** The full test: its button and its panel (step 4). */
  testButton: ReactNode;
  testPanel: ReactNode;
  /** The last full test succeeded. */
  tested: boolean;
  /** The access whose user and password it can use, the one it uses, and why it cannot (SDD §6.2). */
  lender: AccessForm | null;
  borrowed: AccessForm | null;
  sharedError: string | null;
}

export function DbAccessSteps(props: DbAccessStepsProps) {
  const { access: a, issues, showErrors, mode, host, hasSftp, onChange } = props;
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const { reduced } = useMotionPreference();
  const err = (key: keyof AccessIssues, text: string) => (showErrors && issues?.[key] ? text : null);
  const tunnel = a.tunnel;
  const setTunnel = (patch: Partial<TunnelForm>) => onChange({ tunnel: { ...tunnel, ...patch } });
  const steps = dbAccessSteps(a, issues, props.tested);
  const shown = host.trim() || t('servers.editor.tunnel.theServer');

  const body: Record<DbStepId, ReactNode> = {
    reach: (
      <div className="flex flex-col gap-3">
        <Segmented
          label={t('servers.editor.tunnel.modes.label')}
          size="sm"
          value={tunnel.mode}
          onChange={(m) => onChange({ tunnel: withTunnelMode(tunnel, m, hasSftp) })}
          options={MODES.map((m) => ({ value: m, label: t(`servers.editor.tunnel.modes.${m}`) }))}
        />
        <p className="text-xs leading-relaxed text-fg-3">{t(`servers.editor.tunnel.modeHints.${tunnel.mode}`, { host: shown })}</p>
        {tunnel.mode === 'bastion' && (
          <Field
            label={t('servers.editor.tunnel.host')}
            error={err('tunnelHost', tunnel.host.trim() ? t('servers.editor.errors.tunnelHostInvalid') : t('servers.editor.errors.tunnelHostRequired'))}
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                autoComplete="off"
                spellCheck={false}
                placeholder={t('servers.editor.tunnel.hostPlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={tunnel.host}
                onChange={(e) => setTunnel({ host: e.target.value })}
              />
            )}
          </Field>
        )}
        {tunnelOn(tunnel) && (
          <Field
            label={tunnel.mode === 'server' ? t('servers.editor.tunnel.dbHost') : t('servers.editor.tunnel.dbHostBastion')}
            error={err('tunnelDbHost', t('servers.editor.errors.tunnelDbHostInvalid'))}
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                autoComplete="off"
                spellCheck={false}
                placeholder={tunnel.mode === 'server' ? LOOPBACK : host.trim() || LOOPBACK}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={tunnel.dbHost}
                onChange={(e) => setTunnel({ dbHost: e.target.value })}
              />
            )}
          </Field>
        )}
      </div>
    ),
    ssh: <SshStep {...props} err={err} setTunnel={setTunnel} />,
    database: (
      <div className="flex flex-col gap-3">
        <SharedLoginToggle access={a} lender={props.lender} onChange={onChange} error={props.sharedError} />
        <PortUserFields
          port={a.port}
          user={props.borrowed ? props.borrowed.user : a.user}
          userReadOnly={a.loginFrom !== null}
          onPort={(port) => onChange({ port })}
          onUser={(user) => onChange({ user })}
          portError={err('port', t('servers.editor.errors.portRange'))}
          userError={err('user', t('servers.editor.errors.userRequired'))}
        />
        {a.loginFrom === null && (
          <PasswordField
            value={a.password}
            kept={mode === 'edit' && a.hasSecret}
            error={err('password', t('servers.editor.errors.passwordRequired'))}
            onChange={(password) => onChange({ password })}
          />
        )}
        {a.kind === 'mongo' && (
          <Field label={ts('mongo.authSource')} hint={ts('mongo.authSourceHint')}>
            {({ id, describedBy }) => (
              <TextInput
                id={id}
                mono
                spellCheck={false}
                aria-describedby={describedBy}
                value={a.authSource}
                onChange={(e) => onChange({ authSource: e.target.value })}
              />
            )}
          </Field>
        )}
        <div className="flex flex-col items-start gap-1.5">
          <span className="text-xs font-medium text-fg-2">{t('servers.editor.tls')}</span>
          <Segmented
            label={t('servers.editor.tls')}
            size="sm"
            value={a.tls}
            onChange={(tls) => onChange({ tls })}
            options={(a.kind === 'mongo' ? MONGO_TLS : TLS).map((v) => ({ value: v, label: t(`servers.editor.tlsOptions.${v}`) }))}
          />
          {a.kind === 'mongo' && <p className="text-xs leading-relaxed text-fg-3">{ts('mongo.tlsHint')}</p>}
        </div>
        {a.kind === 'mongo' && <p className="text-xs leading-relaxed text-fg-3">{ts('mongo.toolsHint')}</p>}
        {a.kind === 'postgres' && <p className="text-xs leading-relaxed text-fg-3">{t('servers.editor.pgDumpHint')}</p>}
      </div>
    ),
    test: (
      <div className="flex flex-col gap-3">
        <div>{props.testButton}</div>
        {props.testPanel}
      </div>
    ),
  };

  return (
    <ol aria-label={t('servers.editor.tunnel.steps.label')} className="flex flex-col" data-testid="db-steps">
      <AnimatePresence initial={false}>
        {steps.map((step, i) => (
          <motion.li
            key={step.id}
            layout={reduced ? false : 'position'}
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : spring.soft}
            className="relative flex gap-3 pb-4 last:pb-0"
            data-step={step.id}
            data-done={step.done}
          >
            {/* The rail that joins the steps. */}
            {i < steps.length - 1 && <span aria-hidden className="absolute top-7 bottom-0 left-[11px] w-px bg-border-1" />}
            <StepMark index={i + 1} done={step.done} />
            <section className="min-w-0 flex-1" aria-labelledby={`step-${a.kind}-${step.id}`}>
              <h4 id={`step-${a.kind}-${step.id}`} className="flex items-center gap-2 text-sm font-semibold text-fg-1">
                {t(`servers.editor.tunnel.steps.${step.id}`)}
                <span className="sr-only">· {step.done ? t('servers.editor.tunnel.steps.done') : t('servers.editor.tunnel.steps.pending')}</span>
              </h4>
              <p className="mt-0.5 mb-2.5 text-xs leading-relaxed text-fg-3">{t(`servers.editor.tunnel.steps.${step.id}Why`)}</p>
              {body[step.id]}
            </section>
          </motion.li>
        ))}
      </AnimatePresence>
    </ol>
  );
}

function StepMark({ index, done }: { index: number; done: boolean }) {
  const { reduced } = useMotionPreference();
  return (
    <span
      aria-hidden
      className={cx(
        'relative z-[1] grid size-6 shrink-0 place-items-center rounded-full border text-[11px] font-semibold transition-colors duration-200',
        done ? 'border-ok/50 bg-tint-ok text-ok' : 'border-border-2 bg-bg-1 text-fg-2',
      )}
    >
      <AnimatePresence mode="wait" initial={false}>
        <motion.span
          key={done ? 'done' : 'n'}
          initial={{ opacity: 0, scale: reduced ? 1 : 0.6 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={{ opacity: 0 }}
          transition={reduced ? reducedPreset : quick}
        >
          {done ? <Check size={12} strokeWidth={3} /> : index}
        </motion.span>
      </AnimatePresence>
    </span>
  );
}

/** Step 2: the SSH login (the SFTP one, or its own) and "Probar SSH". */
function SshStep({
  access: a,
  mode,
  hasSftp,
  sftp,
  serverId,
  host,
  serverName,
  onTrusted,
  saveBeforeTest,
  borrowed,
  err,
  setTunnel,
}: DbAccessStepsProps & { err: (key: keyof AccessIssues, text: string) => string | null; setTunnel: (patch: Partial<TunnelForm>) => void }) {
  const { t } = useTranslation();
  const tunnel = a.tunnel;
  const [runKey, setRunKey] = useState(0);
  const [saving, setSaving] = useState(false);
  const sftpLogin = usesSftpLogin(tunnel);
  const run = async () => {
    if (saveBeforeTest) {
      setSaving(true);
      const id = await saveBeforeTest().finally(() => setSaving(false));
      if (!id) return;
    }
    setRunKey((k) => k + 1);
  };
  const ready = sftpLogin ? hasSftp : Boolean(tunnel.user.trim()) && (tunnel.mode === 'server' ? Boolean(host.trim()) : Boolean(tunnel.host.trim()));
  const button = (
    <Button size="sm" icon={<KeyRound size={13} aria-hidden />} disabled={saving || !ready} onClick={() => void run()}>
      {saveBeforeTest ? t('servers.editor.tunnel.saveAndTest') : t('servers.editor.tunnel.test')}
    </Button>
  );
  return (
    <div className="flex flex-col gap-3">
      {tunnel.mode === 'server' && (
        <div className="flex items-start gap-2.5 rounded-sm border border-border-1 bg-bg-0/30 px-3 py-2.5">
          <div className="min-w-0 flex-1">
            <p className="text-sm font-medium text-fg-1">{t('servers.editor.tunnel.useSftp')}</p>
            <p className="text-xs leading-relaxed text-fg-3">{hasSftp ? t('servers.editor.tunnel.useSftpHint') : t('servers.editor.tunnel.noSftp')}</p>
          </div>
          <Switch
            checked={sftpLogin}
            disabled={!hasSftp && !tunnel.useSftp}
            onCheckedChange={(useSftp) => setTunnel({ useSftp })}
            label={t('servers.editor.tunnel.useSftp')}
          />
        </div>
      )}
      {sftpLogin && !hasSftp && <p className="text-xs text-err">{t('servers.editor.tunnel.noSftp')}</p>}
      {!sftpLogin && (
        <>
          <PortUserFields
            port={tunnel.port}
            user={tunnel.user}
            onPort={(port) => setTunnel({ port })}
            onUser={(user) => setTunnel({ user })}
            portError={err('tunnelPort', t('servers.editor.errors.portRange'))}
            userError={err('tunnelUser', t('servers.editor.errors.tunnelUserRequired'))}
            portLabel={t('servers.editor.tunnel.port')}
            userLabel={t('servers.editor.tunnel.user')}
          />
          <SshAuthFields
            auth={tunnel.auth}
            password={tunnel.password}
            privateKeyPath={tunnel.privateKeyPath}
            passphrase={tunnel.passphrase}
            kept={mode === 'edit' && tunnel.hasSecret}
            onChange={setTunnel}
            passwordError={err('tunnelPassword', t('servers.editor.errors.passwordRequired'))}
            keyPathError={err('tunnelKeyPath', t('servers.editor.errors.keyPathRequired'))}
          />
        </>
      )}
      <KeyStatus
        trusted={sftpLogin || Boolean(tunnel.hostKey)}
        text={
          sftpLogin
            ? t('servers.editor.tunnel.hostKeySftp')
            : tunnel.hostKey
              ? t('servers.editor.tunnel.hostKeyTrusted', { fingerprint: shortFingerprint(tunnel.hostKey) })
              : t('servers.editor.tunnel.hostKeyPending')
        }
      />
      <div>{saveBeforeTest ? <Tooltip content={t('servers.test.saveAndRunHint')}>{button}</Tooltip> : button}</div>
      <AccessTestPanel
        {...(serverId ? { serverId } : {})}
        host={host.trim()}
        serverName={serverName.trim() || host.trim()}
        access={toAccessInput(a, borrowed)}
        kindLabel={t('servers.editor.tunnel.title')}
        runKey={runKey}
        tunnelOnly
        {...(sftp ? { sftp } : {})}
        onTrusted={(fingerprint) => onTrusted(withTrustedKey(a, fingerprint))}
      />
    </div>
  );
}
