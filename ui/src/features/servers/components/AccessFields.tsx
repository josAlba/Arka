/** One access of the server editor: its fields, its host key and "Probar acceso". */
import { LockOpen, Network, PlugZap, ShieldAlert, ShieldCheck, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, Field, IconButton, Segmented, Switch, TextInput, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { FtpSecurity, TlsMode } from '@/lib/contracts';
import { shortFingerprint } from '../model/fingerprint';
import { ftpPortFor, isDatabase, toAccessInput, withTrustedKey, type AccessForm, type TunnelForm } from '../model/form';
import type { AccessIssues } from '../model/validation';
import { AccessTestPanel } from './AccessTestPanel';
import { DockerFields } from './DockerFields';
import { ACCESS_ICON } from './accessIcons';

const TLS: TlsMode[] = ['disabled', 'preferred', 'required'];
const FTP_SECURITY: FtpSecurity[] = ['explicitTls', 'implicitTls', 'plain'];

export interface AccessFieldsProps {
  access: AccessForm;
  issues: AccessIssues | undefined;
  showErrors: boolean;
  mode: 'create' | 'edit';
  serverId?: string;
  host: string;
  serverName: string;
  onChange: (patch: Partial<AccessForm>) => void;
  /** The host key was trusted (TOFU) in the backend: show it, the form is not dirty. */
  onTrusted?: (patch: Partial<AccessForm>) => void;
  onRemove: () => void;
  /**
   * The backend only tests what is saved: the button becomes "Guardar y probar"
   * and saves the server first (resolves with its id, or `null` if it could not).
   */
  saveBeforeTest?: () => Promise<string | null>;
  /** The server has an SFTP access (Docker can reuse its credentials). */
  hasSftp?: boolean;
}

/** A trusted / pending fingerprint line. */
function KeyStatus({ trusted, text }: { trusted: boolean; text: string }) {
  return (
    <p className={trusted ? 'flex items-center gap-1.5 text-xs text-ok' : 'flex items-center gap-1.5 text-xs text-warn'}>
      {trusted ? <ShieldCheck size={13} aria-hidden /> : <ShieldAlert size={13} aria-hidden />}
      {text}
    </p>
  );
}

interface SecretFieldsProps {
  auth: 'password' | 'key';
  password: string;
  privateKeyPath: string;
  passphrase: string;
  kept: boolean;
  onChange: (patch: { auth?: 'password' | 'key'; password?: string; privateKeyPath?: string; passphrase?: string }) => void;
  passwordError: string | null;
  keyPathError: string | null;
}

/** SSH authentication (SFTP and tunnels): key or password. */
function SshAuthFields({ auth, password, privateKeyPath, passphrase, kept, onChange, passwordError, keyPathError }: SecretFieldsProps) {
  const { t } = useTranslation();
  return (
    <>
      <div className="flex flex-col items-start gap-1.5">
        <span className="text-xs font-medium text-fg-2">{t('servers.editor.auth')}</span>
        <Segmented
          label={t('servers.editor.auth')}
          size="sm"
          value={auth}
          onChange={(value) => onChange({ auth: value })}
          options={[
            { value: 'key', label: t('servers.editor.authKey') },
            { value: 'password', label: t('servers.editor.authPassword') },
          ]}
        />
      </div>
      {auth === 'password' ? (
        <PasswordField value={password} kept={kept} error={passwordError} onChange={(value) => onChange({ password: value })} />
      ) : (
        <div className="grid grid-cols-2 gap-3">
          <Field label={t('servers.editor.keyPath')} error={keyPathError}>
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                spellCheck={false}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={privateKeyPath}
                onChange={(e) => onChange({ privateKeyPath: e.target.value })}
              />
            )}
          </Field>
          <Field label={t('servers.editor.passphrase')} hint={kept ? t('servers.editor.passwordKept') : t('servers.editor.passphraseHint')}>
            {({ id, describedBy }) => (
              <TextInput
                id={id}
                type="password"
                autoComplete="new-password"
                aria-describedby={describedBy}
                value={passphrase}
                onChange={(e) => onChange({ passphrase: e.target.value })}
              />
            )}
          </Field>
        </div>
      )}
    </>
  );
}

function PasswordField({ value, kept, error, onChange, label }: { value: string; kept: boolean; error: string | null; onChange: (v: string) => void; label?: string }) {
  const { t } = useTranslation();
  return (
    <Field label={label ?? t('servers.editor.password')} hint={kept ? t('servers.editor.passwordKept') : undefined} error={error}>
      {({ id, describedBy, invalid }) => (
        <TextInput
          id={id}
          type="password"
          autoComplete="new-password"
          placeholder={kept ? '••••••••••' : undefined}
          aria-describedby={describedBy}
          aria-invalid={invalid || undefined}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
      )}
    </Field>
  );
}

function PortUserFields({
  port,
  user,
  onPort,
  onUser,
  portError,
  userError,
  portLabel,
  userLabel,
  hostField,
}: {
  port: number;
  user: string;
  onPort: (p: number) => void;
  onUser: (u: string) => void;
  portError: string | null;
  userError: string | null;
  portLabel?: string;
  userLabel?: string;
  hostField?: ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <div className={hostField ? 'grid grid-cols-[1fr_96px_1fr] gap-3' : 'grid grid-cols-[96px_1fr] gap-3'}>
      {hostField}
      <Field label={portLabel ?? t('servers.editor.port')} error={portError}>
        {({ id, describedBy, invalid }) => (
          <TextInput
            id={id}
            mono
            type="number"
            inputMode="numeric"
            min={1}
            max={65535}
            aria-describedby={describedBy}
            aria-invalid={invalid || undefined}
            value={Number.isFinite(port) ? port : ''}
            onChange={(e) => onPort(e.target.valueAsNumber)}
          />
        )}
      </Field>
      <Field label={userLabel ?? t('servers.editor.user')} error={userError}>
        {({ id, describedBy, invalid }) => (
          <TextInput
            id={id}
            mono
            autoComplete="off"
            spellCheck={false}
            aria-describedby={describedBy}
            aria-invalid={invalid || undefined}
            value={user}
            onChange={(e) => onUser(e.target.value)}
          />
        )}
      </Field>
    </div>
  );
}

/** The SSH tunnel of a database access. */
function TunnelFields({
  tunnel,
  onChange,
  err,
  kept,
}: {
  tunnel: TunnelForm;
  onChange: (patch: Partial<TunnelForm>) => void;
  err: (key: keyof AccessIssues, text: string) => string | null;
  kept: boolean;
}) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  return (
    <div className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-0/30 px-3.5 py-3">
      <div className="flex items-center gap-2.5">
        <Network size={14} className="text-fg-3" aria-hidden />
        <span className="flex-1 text-sm font-medium text-fg-1">{t('servers.editor.tunnel.toggle')}</span>
        <Switch checked={tunnel.enabled} onCheckedChange={(enabled) => onChange({ enabled })} label={t('servers.editor.tunnel.toggle')} />
      </div>
      <AnimatePresence initial={false}>
        {tunnel.enabled && (
          <motion.div
            key="tunnel"
            role="group"
            aria-label={t('servers.editor.tunnel.title')}
            initial={{ opacity: 0, y: reduced ? 0 : -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : spring.soft}
            className="flex flex-col gap-3"
          >
            <p className="text-xs leading-relaxed text-fg-3">{t('servers.editor.tunnel.hint')}</p>
            <PortUserFields
              port={tunnel.port}
              user={tunnel.user}
              onPort={(port) => onChange({ port })}
              onUser={(user) => onChange({ user })}
              portError={err('tunnelPort', t('servers.editor.errors.portRange'))}
              userError={err('tunnelUser', t('servers.editor.errors.tunnelUserRequired'))}
              portLabel={t('servers.editor.tunnel.port')}
              userLabel={t('servers.editor.tunnel.user')}
              hostField={
                <Field
                  label={t('servers.editor.tunnel.host')}
                  error={err(
                    'tunnelHost',
                    tunnel.host.trim() ? t('servers.editor.errors.tunnelHostInvalid') : t('servers.editor.errors.tunnelHostRequired'),
                  )}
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
                      onChange={(e) => onChange({ host: e.target.value })}
                    />
                  )}
                </Field>
              }
            />
            <SshAuthFields
              auth={tunnel.auth}
              password={tunnel.password}
              privateKeyPath={tunnel.privateKeyPath}
              passphrase={tunnel.passphrase}
              kept={kept && tunnel.hasSecret}
              onChange={onChange}
              passwordError={err('tunnelPassword', t('servers.editor.errors.passwordRequired'))}
              keyPathError={err('tunnelKeyPath', t('servers.editor.errors.keyPathRequired'))}
            />
            <KeyStatus
              trusted={Boolean(tunnel.hostKey)}
              text={
                tunnel.hostKey
                  ? t('servers.editor.tunnel.hostKeyTrusted', { fingerprint: shortFingerprint(tunnel.hostKey) })
                  : t('servers.editor.tunnel.hostKeyPending')
              }
            />
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

export function AccessFields({
  access: a,
  issues,
  showErrors,
  mode,
  serverId,
  host,
  serverName,
  onChange,
  onTrusted,
  onRemove,
  saveBeforeTest,
  hasSftp = false,
}: AccessFieldsProps) {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const [runKey, setRunKey] = useState(0);
  const [saving, setSaving] = useState(false);
  const test = async () => {
    if (saveBeforeTest) {
      setSaving(true);
      const id = await saveBeforeTest().finally(() => setSaving(false));
      if (!id) return;
    }
    setRunKey((k) => k + 1);
  };
  const tunnelOn = isDatabase(a.kind) && a.tunnel.enabled;
  const testButton = (
    <Button
      size="sm"
      icon={<PlugZap size={13} aria-hidden />}
      disabled={
        saving ||
        !host.trim() ||
        (a.kind !== 'local' && !(a.kind === 'docker' && a.docker.via !== 'ssh') && !a.user.trim()) ||
        (a.kind === 'docker' && a.docker.via === 'sftp' && !hasSftp) ||
        (tunnelOn && (!a.tunnel.host.trim() || !a.tunnel.user.trim()))
      }
      onClick={() => void test()}
    >
      {saveBeforeTest ? t('servers.test.saveAndRun') : runKey > 0 ? t('servers.test.again') : t('servers.test.run')}
    </Button>
  );
  const Icon = ACCESS_ICON[a.kind];
  const kindLabel = t(`access.${a.kind}`);
  const err = (key: keyof AccessIssues, text: string) => (showErrors && issues?.[key] ? text : null);
  const keptSecret = mode === 'edit' && a.hasSecret;

  return (
    <motion.section
      layout={!reduced}
      initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8, scale: 0.98 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.98 }}
      transition={reduced ? reducedPreset : spring.soft}
      aria-label={kindLabel}
      className="rounded-md border border-border-2 bg-bg-2"
    >
      <header className="flex items-center gap-3 border-b border-border-1 px-4 py-2.5">
        <span className="grid size-7 place-items-center rounded-sm bg-hover text-fg-2">
          <Icon size={15} aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <h3 className="text-sm font-semibold text-fg-1">{kindLabel}</h3>
          <p className="truncate text-xs text-fg-3">{t(`servers.editor.kindHint.${a.kind}`)}</p>
        </div>
        {saveBeforeTest ? <Tooltip content={t('servers.test.saveAndRunHint')}>{testButton}</Tooltip> : testButton}
        <IconButton size="sm" label={t('servers.editor.remove', { kind: kindLabel })} icon={<X size={14} />} onClick={onRemove} />
      </header>

      <div className="flex flex-col gap-3 px-4 py-3.5">
        {a.kind === 'local' ? (
          <p className="text-sm leading-relaxed text-fg-2">{t('servers.editor.localBody')}</p>
        ) : a.kind === 'docker' ? (
          <DockerFields
            docker={a.docker}
            hasSftp={hasSftp}
            onChange={(patch) => onChange({ docker: { ...a.docker, ...patch } })}
            sftpError={err('dockerSftp', t('servers.docker.sftpMissing'))}
            socketError={err('dockerSocket', t('servers.docker.socketInvalid'))}
            login={
              <>
                <PortUserFields
                  port={a.port}
                  user={a.user}
                  onPort={(port) => onChange({ port })}
                  onUser={(user) => onChange({ user })}
                  portError={err('port', t('servers.editor.errors.portRange'))}
                  userError={err('user', t('servers.editor.errors.userRequired'))}
                />
                <SshAuthFields
                  auth={a.auth}
                  password={a.password}
                  privateKeyPath={a.privateKeyPath}
                  passphrase={a.passphrase}
                  kept={keptSecret}
                  onChange={onChange}
                  passwordError={err('password', t('servers.editor.errors.passwordRequired'))}
                  keyPathError={err('keyPath', t('servers.editor.errors.keyPathRequired'))}
                />
                <KeyStatus
                  trusted={Boolean(a.hostKey)}
                  text={
                    a.hostKey
                      ? t('servers.editor.hostKeyTrusted', { fingerprint: shortFingerprint(a.hostKey) })
                      : t('servers.editor.hostKeyPending')
                  }
                />
              </>
            }
          />
        ) : (
          <>
            <PortUserFields
              port={a.port}
              user={a.user}
              onPort={(port) => onChange({ port })}
              onUser={(user) => onChange({ user })}
              portError={err('port', t('servers.editor.errors.portRange'))}
              userError={err('user', t('servers.editor.errors.userRequired'))}
            />

            {a.kind === 'sftp' ? (
              <SshAuthFields
                auth={a.auth}
                password={a.password}
                privateKeyPath={a.privateKeyPath}
                passphrase={a.passphrase}
                kept={keptSecret}
                onChange={onChange}
                passwordError={err('password', t('servers.editor.errors.passwordRequired'))}
                keyPathError={err('keyPath', t('servers.editor.errors.keyPathRequired'))}
              />
            ) : (
              <PasswordField
                value={a.password}
                kept={keptSecret}
                error={err('password', t('servers.editor.errors.passwordRequired'))}
                onChange={(password) => onChange({ password })}
              />
            )}

            {isDatabase(a.kind) && (
              <div className="flex flex-col items-start gap-1.5">
                <span className="text-xs font-medium text-fg-2">{t('servers.editor.tls')}</span>
                <Segmented
                  label={t('servers.editor.tls')}
                  size="sm"
                  value={a.tls}
                  onChange={(tls) => onChange({ tls })}
                  options={TLS.map((v) => ({ value: v, label: t(`servers.editor.tlsOptions.${v}`) }))}
                />
              </div>
            )}

            {a.kind === 'postgres' && <p className="text-xs leading-relaxed text-fg-3">{t('servers.editor.pgDumpHint')}</p>}

            {a.kind === 'ftp' && (
              <div className="flex flex-col items-start gap-1.5">
                <span className="text-xs font-medium text-fg-2">{t('servers.editor.ftpSecurity')}</span>
                <Segmented
                  label={t('servers.editor.ftpSecurity')}
                  size="sm"
                  value={a.ftpSecurity}
                  onChange={(ftpSecurity) => onChange({ ftpSecurity, port: ftpPortFor(ftpSecurity, a.port) })}
                  options={FTP_SECURITY.map((v) => ({ value: v, label: t(`servers.editor.ftpSecurityOptions.${v}`) }))}
                />
                {a.ftpSecurity === 'plain' ? (
                  <p role="note" className="flex items-start gap-1.5 text-xs leading-relaxed text-warn">
                    <LockOpen size={13} className="mt-px shrink-0" aria-hidden />
                    {t('servers.editor.ftpPlainWarning')}
                  </p>
                ) : a.hostKey ? (
                  <KeyStatus trusted text={t('servers.editor.ftpCertTrusted', { fingerprint: shortFingerprint(a.hostKey) })} />
                ) : (
                  <p className="text-xs leading-relaxed text-fg-3">{t('servers.editor.ftpCertHint')}</p>
                )}
              </div>
            )}

            {isDatabase(a.kind) && (
              <TunnelFields tunnel={a.tunnel} onChange={(patch) => onChange({ tunnel: { ...a.tunnel, ...patch } })} err={err} kept={mode === 'edit'} />
            )}

            {a.kind === 'sftp' && (
              <KeyStatus
                trusted={Boolean(a.hostKey)}
                text={
                  a.hostKey
                    ? t('servers.editor.hostKeyTrusted', { fingerprint: shortFingerprint(a.hostKey) })
                    : t('servers.editor.hostKeyPending')
                }
              />
            )}
          </>
        )}

        <AccessTestPanel
          {...(serverId ? { serverId } : {})}
          host={host.trim()}
          serverName={serverName.trim() || host.trim()}
          access={toAccessInput(a)}
          kindLabel={kindLabel}
          runKey={runKey}
          onTrusted={(fingerprint) => {
            const patch = withTrustedKey(a, fingerprint);
            if (onTrusted) onTrusted(patch);
            else onChange(patch);
          }}
        />
      </div>
    </motion.section>
  );
}
