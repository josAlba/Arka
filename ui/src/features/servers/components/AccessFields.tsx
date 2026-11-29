/** One access of the server editor: its fields, its host key and "Probar acceso". */
import { LockOpen, PlugZap, ShieldAlert, X } from 'lucide-react';
import { motion } from 'motion/react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, spring } from '@/design-system/motion';
import { Button, IconButton, Segmented, Switch, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { FtpSecurity, SftpLoginDto } from '@/lib/contracts';
import { shortFingerprint } from '../model/fingerprint';
import { ftpPortFor, isDatabase, toAccessInput, tunnelOn, usesSftpLogin, withTrustedKey, type AccessForm } from '../model/form';
import type { AccessIssues } from '../model/validation';
import { KeyStatus, PasswordField, PortUserFields, SharedLoginToggle, SshAuthFields } from './AccessParts';
import { AccessTestPanel } from './AccessTestPanel';
import { DbAccessSteps } from './DbAccessSteps';
import { DockerFields } from './DockerFields';
import { LocalFolderField } from './LocalFolderField';
import { ACCESS_ICON } from './accessIcons';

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
  /** The server has an SFTP access (Docker and database tunnels can reuse its credentials). */
  hasSftp?: boolean;
  /** Its login, for a database tunnel that borrows it ("Probar SSH" in the mock backend). */
  sftp?: SftpLoginDto;
  /** The access whose user and password this one can use (SDD §6.2). */
  lender?: AccessForm | null;
}

/** Redis (RF-57): optional ACL user and password, and how the RDB is copied. */
function RedisFields({
  access: a,
  onChange,
  err,
  kept,
  hasSftp,
  lender,
  borrowed,
  sharedError,
}: {
  access: AccessForm;
  onChange: (patch: Partial<AccessForm>) => void;
  err: (key: keyof AccessIssues, text: string) => string | null;
  kept: boolean;
  hasSftp: boolean;
  lender: AccessForm | null;
  borrowed: AccessForm | null;
  sharedError: string | null;
}) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const shared = a.loginFrom !== null;
  return (
    <>
      <SharedLoginToggle access={a} lender={lender} onChange={onChange} error={sharedError} />
      <PortUserFields
        port={a.port}
        user={borrowed ? borrowed.user : a.user}
        userReadOnly={shared}
        onPort={(port) => onChange({ port })}
        onUser={(user) => onChange({ user })}
        portError={err('port', t('servers.editor.errors.portRange'))}
        userError={null}
        userLabel={ts('redis.user')}
      />
      {!shared && (
        <PasswordField
          label={ts('redis.password')}
          value={a.password}
          kept={kept && !a.clearPassword}
          error={null}
          onChange={(password) => onChange({ password, clearPassword: false })}
        />
      )}
      {kept && !shared && (
        <div className="flex items-center gap-2 text-xs text-fg-2">
          <Switch
            checked={a.clearPassword}
            onCheckedChange={(clearPassword) => onChange({ clearPassword, password: '' })}
            label={ts('redis.clearPassword')}
          />
          <span aria-hidden>{ts('redis.clearPassword')}</span>
        </div>
      )}
      <div className="flex flex-col items-start gap-1.5">
        <span className="text-xs font-medium text-fg-2">{ts('redis.copy')}</span>
        <Segmented
          label={ts('redis.copy')}
          size="sm"
          value={a.redisCopy}
          onChange={(redisCopy) => onChange({ redisCopy })}
          options={[
            { value: 'ssh', label: ts('redis.copySsh') },
            { value: 'network', label: ts('redis.copyNetwork') },
          ]}
        />
        {a.redisCopy === 'ssh' && <p className="text-xs leading-relaxed text-fg-3">{ts('redis.copySshHint')}</p>}
        {a.redisCopy === 'ssh' && !hasSftp && (
          <p role="alert" className="flex items-start gap-1.5 text-xs leading-relaxed text-warn">
            <ShieldAlert size={13} className="mt-px shrink-0" aria-hidden />
            {ts('redis.sftpMissing')}
          </p>
        )}
        {a.redisCopy === 'network' && (
          <p role="note" className="flex items-start gap-1.5 text-xs leading-relaxed text-warn">
            <LockOpen size={13} className="mt-px shrink-0" aria-hidden />
            {ts('redis.copyNetworkHint')}
          </p>
        )}
      </div>
    </>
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
  sftp,
  lender = null,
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
  const [tested, setTested] = useState(false);
  const tunnel = isDatabase(a.kind) && tunnelOn(a.tunnel) ? a.tunnel : null;
  // The access whose login it borrows (SDD §6.2): the test uses that user and password.
  const borrowed = a.loginFrom && lender?.kind === a.loginFrom ? lender : null;
  const testButton = (
    <Button
      size="sm"
      icon={<PlugZap size={13} aria-hidden />}
      disabled={
        saving ||
        (!host.trim() && a.kind !== 'local' && !(a.kind === 'docker' && a.docker.via === 'local')) ||
        (a.kind !== 'local' && a.kind !== 'redis' && !(a.kind === 'docker' && a.docker.via !== 'ssh') && !(borrowed ? borrowed.user : a.user).trim()) ||
        (a.kind === 'redis' && a.redisCopy === 'ssh' && !hasSftp) ||
        (a.kind === 'docker' && a.docker.via === 'sftp' && !hasSftp) ||
        (tunnel !== null &&
          ((tunnel.mode === 'bastion' && !tunnel.host.trim()) || (usesSftpLogin(tunnel) ? !hasSftp : !tunnel.user.trim())))
      }
      onClick={() => void test()}
    >
      {saveBeforeTest ? t('servers.test.saveAndRun') : runKey > 0 ? t('servers.test.again') : t('servers.test.run')}
    </Button>
  );
  const wrappedTestButton = saveBeforeTest ? <Tooltip content={t('servers.test.saveAndRunHint')}>{testButton}</Tooltip> : testButton;
  const testPanel = (
    <AccessTestPanel
      {...(serverId ? { serverId } : {})}
      host={host.trim() || 'localhost'}
      serverName={serverName.trim() || host.trim() || 'localhost'}
      access={toAccessInput(a, borrowed)}
      kindLabel={t(`access.${a.kind}`)}
      runKey={runKey}
      {...(sftp ? { sftp } : {})}
      onResult={setTested}
      onTrusted={(fingerprint) => {
        const patch = withTrustedKey(a, fingerprint);
        if (onTrusted) onTrusted(patch);
        else onChange(patch);
      }}
    />
  );
  const Icon = ACCESS_ICON[a.kind];
  const kindLabel = t(`access.${a.kind}`);
  const err = (key: keyof AccessIssues, text: string) => (showErrors && issues?.[key] ? text : null);
  const keptSecret = mode === 'edit' && a.hasSecret;
  const sharedError = issues?.loginFrom ? t('servers.editor.sharedLogin.missing', { kind: t(`access.${a.loginFrom ?? 'sftp'}`) }) : null;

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
        {!isDatabase(a.kind) && wrappedTestButton}
        <IconButton size="sm" label={t('servers.editor.remove', { kind: kindLabel })} icon={<X size={14} />} onClick={onRemove} />
      </header>

      <div className="flex flex-col gap-3 px-4 py-3.5">
        {a.kind === 'local' ? (
          <>
            <p className="text-sm leading-relaxed text-fg-2">{t('servers.editor.localBody')}</p>
            <LocalFolderField access={a} onChange={onChange} error={err('folder', t('servers.editor.localFolder.invalid'))} />
          </>
        ) : isDatabase(a.kind) ? (
          <DbAccessSteps
            access={a}
            issues={issues}
            showErrors={showErrors}
            mode={mode}
            {...(serverId ? { serverId } : {})}
            host={host}
            serverName={serverName}
            kindLabel={kindLabel}
            hasSftp={hasSftp}
            {...(sftp ? { sftp } : {})}
            onChange={onChange}
            onTrusted={onTrusted ?? onChange}
            {...(saveBeforeTest ? { saveBeforeTest } : {})}
            testButton={wrappedTestButton}
            testPanel={testPanel}
            tested={tested}
            lender={lender}
            borrowed={borrowed}
            sharedError={sharedError}
          />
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
        ) : a.kind === 'redis' ? (
          <RedisFields
            access={a}
            onChange={onChange}
            err={err}
            kept={keptSecret}
            hasSftp={hasSftp}
            lender={lender}
            borrowed={borrowed}
            sharedError={sharedError}
          />
        ) : (
          <>
            {a.kind === 'ftp' && <SharedLoginToggle access={a} lender={lender} onChange={onChange} error={sharedError} />}
            <PortUserFields
              port={a.port}
              user={borrowed ? borrowed.user : a.user}
              userReadOnly={a.loginFrom !== null}
              onPort={(port) => onChange({ port })}
              onUser={(user) => onChange({ user })}
              portError={err('port', t('servers.editor.errors.portRange'))}
              userError={err('user', t('servers.editor.errors.userRequired'))}
            />

            {a.loginFrom !== null ? null : a.kind === 'sftp' ? (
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

        {!isDatabase(a.kind) && testPanel}
      </div>
    </motion.section>
  );
}
