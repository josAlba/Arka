/**
 * The steps of one access (SDD §14.4), built from the same field groups as before
 * (`AccessParts`, `DockerFields`, `LocalFolderField`). Its "Probar" comes from the wizard
 * (`AccessProbe`), which knows when the server has to be saved first.
 */
import { LockOpen, ShieldAlert, Info } from 'lucide-react';
import type { ReactNode } from 'react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { Field, Segmented, Switch, TextInput } from '@/design-system/primitives';
import type { FtpSecurity, TlsMode } from '@/lib/contracts';
import { LOOPBACK } from '@/lib/tunnel';
import { KeyStatus, PasswordField, PortUserFields, SharedLoginToggle, SshAuthFields } from '../../components/AccessParts';
import { DockerFields } from '../../components/DockerFields';
import { LocalFolderField } from '../../components/LocalFolderField';
import { shortFingerprint } from '../../model/fingerprint';
import { ftpPortFor, isDatabase, tunnelOn, type AccessForm, type TunnelForm, type TunnelMode } from '../../model/form';
import type { AccessIssues } from '../../model/validation';
import { savedSftp, type AccessStepId, type WizardDraft } from '../model/flow';
import { StepTitle } from '../StepTitle';

const FTP_SECURITY: FtpSecurity[] = ['explicitTls', 'implicitTls', 'plain'];
const TLS: TlsMode[] = ['disabled', 'preferred', 'required'];
/** The MongoDB tools only know "TLS" or "no TLS". */
const MONGO_TLS: TlsMode[] = ['disabled', 'required'];
const MODES: TunnelMode[] = ['server', 'bastion', 'none'];

export interface StepAccessProps {
  step: AccessStepId;
  draft: WizardDraft;
  access: AccessForm;
  /** Shows the error of a field (once touched, or after trying to go on). */
  err: (key: keyof AccessIssues, text: string) => string | null;
  onChange: (patch: Partial<AccessForm>) => void;
  onTunnelMode: (mode: TunnelMode) => void;
  onTunnelAsSftp: (on: boolean) => void;
  /** The access whose user and password it can use, and the one it uses (SDD §6.2). */
  lender: AccessForm | null;
  borrowed: AccessForm | null;
  /** "Probar SSH" of the ssh step (`null`: tested with the database at the end). */
  sshProbe: ReactNode;
  /** "Probar" of the test step. */
  probe: ReactNode;
  /** The last full test succeeded. */
  tested: boolean;
}

export function StepAccess(props: StepAccessProps) {
  const { step, access: a, draft } = props;
  const { t } = useTranslation();
  const kind = t(`serverWizard.kind.choices.${a.kind}`);
  const title = `${kind} · ${t(`serverWizard.access.title.${step}`)}`;
  return (
    <>
      <StepTitle title={title} body={t(`serverWizard.access.body.${step}`)} />
      <div className="flex max-w-[640px] flex-col gap-4">
        {draft.sqlite && step !== 'test' && <Note>{t('serverWizard.access.sqliteNote')}</Note>}
        {step === 'connection' && <Connection {...props} />}
        {step === 'security' && <Security {...props} />}
        {step === 'reach' && <Reach {...props} />}
        {step === 'ssh' && <Ssh {...props} />}
        {step === 'jump' && <Jump {...props} />}
        {step === 'database' && <Database {...props} />}
        {step === 'folder' && (
          <>
            <p className="text-sm leading-relaxed text-fg-2">{t('servers.editor.localBody')}</p>
            <LocalFolderField access={a} onChange={props.onChange} error={props.err('folder', t('servers.editor.localFolder.invalid'))} />
          </>
        )}
        {step === 'test' && <Test {...props} />}
      </div>
    </>
  );
}

function Note({ children }: { children: ReactNode }) {
  return (
    <p role="note" className="flex items-start gap-2 rounded-sm border border-border-1 bg-bg-0/40 px-3 py-2.5 text-xs leading-relaxed text-fg-2">
      <Info size={14} className="mt-px shrink-0 text-info" aria-hidden />
      <span>{children}</span>
    </p>
  );
}

function hostKeyText(t: TFunction, hostKey: string | undefined): string {
  return hostKey ? t('servers.editor.hostKeyTrusted', { fingerprint: shortFingerprint(hostKey) }) : t('serverWizard.access.keyAtTest');
}

/** The login of SFTP, FTP, Redis or Docker. */
function Connection({ access: a, draft, err, onChange, lender, borrowed }: StepAccessProps) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const kept = a.hasSecret;
  const hasSftp = Boolean(savedSftp(draft));
  const sharedError = err('loginFrom', t('servers.editor.sharedLogin.missing', { kind: t(`access.${a.loginFrom ?? 'sftp'}`) }));
  const sshLogin = (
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
        kept={kept}
        onChange={onChange}
        passwordError={err('password', t('servers.editor.errors.passwordRequired'))}
        keyPathError={err('keyPath', t('servers.editor.errors.keyPathRequired'))}
      />
      <KeyStatus trusted={Boolean(a.hostKey)} text={hostKeyText(t, a.hostKey)} />
    </>
  );
  if (a.kind === 'sftp') return sshLogin;
  if (a.kind === 'docker') {
    return (
      <DockerFields
        docker={a.docker}
        hasSftp={hasSftp}
        onChange={(patch) => onChange({ docker: { ...a.docker, ...patch } })}
        sftpError={err('dockerSftp', t('servers.docker.sftpMissing'))}
        socketError={err('dockerSocket', t('servers.docker.socketInvalid'))}
        login={sshLogin}
      />
    );
  }
  const shared = a.loginFrom !== null;
  if (a.kind === 'redis') {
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
            <Switch checked={a.clearPassword} onCheckedChange={(clearPassword) => onChange({ clearPassword, password: '' })} label={ts('redis.clearPassword')} />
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
  // FTP.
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
        userError={err('user', t('servers.editor.errors.userRequired'))}
      />
      {!shared && (
        <PasswordField
          value={a.password}
          kept={kept}
          error={err('password', t('servers.editor.errors.passwordRequired'))}
          onChange={(password) => onChange({ password })}
        />
      )}
    </>
  );
}

/** FTP: explicit or implicit TLS, or plain (with its warning); the port follows the choice. */
function Security({ access: a, onChange }: StepAccessProps) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col items-start gap-2">
      <Segmented
        label={t('servers.editor.ftpSecurity')}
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
      <p className="num text-xs text-fg-3">
        {t('servers.editor.port')}: {a.port}
      </p>
    </div>
  );
}

/** A database: directly, through this same server or through a bastion, and its host from there. */
function Reach({ access: a, draft, err, onChange, onTunnelMode }: StepAccessProps) {
  const { t } = useTranslation();
  const tunnel = a.tunnel;
  const host = draft.server.host.trim();
  const setTunnel = (patch: Partial<TunnelForm>) => onChange({ tunnel: { ...tunnel, ...patch } });
  return (
    <>
      <Segmented
        label={t('servers.editor.tunnel.modes.label')}
        value={tunnel.mode}
        onChange={onTunnelMode}
        options={MODES.map((m) => ({ value: m, label: t(`servers.editor.tunnel.modes.${m}`) }))}
      />
      <p className="text-sm leading-relaxed text-fg-2">{t(`servers.editor.tunnel.modeHints.${tunnel.mode}`, { host: host || t('servers.editor.tunnel.theServer') })}</p>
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
              placeholder={tunnel.mode === 'server' ? LOOPBACK : host || LOOPBACK}
              aria-describedby={describedBy}
              aria-invalid={invalid || undefined}
              value={tunnel.dbHost}
              onChange={(e) => setTunnel({ dbHost: e.target.value })}
            />
          )}
        </Field>
      )}
    </>
  );
}

/** The SSH login of a tunnel: the SFTP access of the server, or one of its own (saved as SFTP too). */
function Ssh({ access: a, draft, err, onChange, onTunnelAsSftp, sshProbe }: StepAccessProps) {
  const { t } = useTranslation();
  const tunnel = a.tunnel;
  const sftp = savedSftp(draft);
  const setTunnel = (patch: Partial<TunnelForm>) => onChange({ tunnel: { ...tunnel, ...patch } });
  const throughServer = tunnel.mode === 'server';
  const borrowsSftp = throughServer && tunnel.useSftp && Boolean(sftp);
  return (
    <>
      {throughServer && sftp && (
        <Choice
          label={t('serverWizard.access.sftpReuse')}
          hint={t('serverWizard.access.sftpReuseHint', { user: sftp.user.trim() || '—' })}
          checked={tunnel.useSftp}
          onChange={(useSftp) => setTunnel({ useSftp })}
        />
      )}
      {!borrowsSftp && (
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
            kept={tunnel.hasSecret}
            onChange={setTunnel}
            passwordError={err('tunnelPassword', t('servers.editor.errors.passwordRequired'))}
            keyPathError={err('tunnelKeyPath', t('servers.editor.errors.keyPathRequired'))}
          />
        </>
      )}
      {throughServer && !sftp && (
        <Choice label={t('serverWizard.access.saveAsSftp')} hint={t('serverWizard.access.saveAsSftpHint')} checked={draft.tunnelAsSftp} onChange={onTunnelAsSftp} />
      )}
      <KeyStatus
        trusted={borrowsSftp ? Boolean(sftp?.hostKey) : Boolean(tunnel.hostKey)}
        text={
          borrowsSftp
            ? hostKeyText(t, sftp?.hostKey)
            : tunnel.hostKey
              ? t('servers.editor.tunnel.hostKeyTrusted', { fingerprint: shortFingerprint(tunnel.hostKey) })
              : sshProbe
                ? t('servers.editor.tunnel.hostKeyPending')
                : t('serverWizard.access.sshTestLater')
        }
      />
      {sshProbe}
    </>
  );
}

/** SFTP: optionally jump through a bastion (`ProxyJump`), with its own login and TOFU key. */
function Jump({ access: a, err, onChange }: StepAccessProps) {
  const { t } = useTranslation();
  const jump = a.jump;
  const setJump = (patch: Partial<typeof jump>) => onChange({ jump: { ...jump, ...patch } });
  return (
    <>
      <Choice
        label={t('serverWizard.access.jump.toggle')}
        hint={t('serverWizard.access.jump.toggleHint')}
        checked={jump.enabled}
        onChange={(enabled) => setJump({ enabled })}
      />
      {jump.enabled && (
        <>
          <Field
            label={t('servers.editor.jump.host')}
            error={err('jumpHost', jump.host.trim() ? t('servers.editor.errors.jumpHostInvalid') : t('servers.editor.errors.jumpHostRequired'))}
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                autoComplete="off"
                spellCheck={false}
                placeholder={t('servers.editor.jump.hostPlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={jump.host}
                onChange={(e) => setJump({ host: e.target.value })}
              />
            )}
          </Field>
          <PortUserFields
            port={jump.port}
            user={jump.user}
            onPort={(port) => setJump({ port })}
            onUser={(user) => setJump({ user })}
            portError={err('jumpPort', t('servers.editor.errors.portRange'))}
            userError={err('jumpUser', t('servers.editor.errors.jumpUserRequired'))}
            portLabel={t('servers.editor.jump.port')}
            userLabel={t('servers.editor.jump.user')}
          />
          <SshAuthFields
            auth={jump.auth}
            password={jump.password}
            privateKeyPath={jump.privateKeyPath}
            passphrase={jump.passphrase}
            kept={jump.hasSecret}
            onChange={setJump}
            passwordError={err('jumpPassword', t('servers.editor.errors.passwordRequired'))}
            keyPathError={err('jumpKeyPath', t('servers.editor.errors.keyPathRequired'))}
          />
          <KeyStatus
            trusted={Boolean(jump.hostKey)}
            text={
              jump.hostKey
                ? t('servers.editor.jump.hostKeyTrusted', { fingerprint: shortFingerprint(jump.hostKey) })
                : t('serverWizard.access.jump.keyAtTest')
            }
          />
          <Note>{t('serverWizard.access.jump.twoKeys')}</Note>
        </>
      )}
    </>
  );
}

/** A switch with its explanation, as one row. */
function Choice({ label, hint, checked, onChange }: { label: string; hint: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <div className="flex items-start gap-3 rounded-md border border-border-1 bg-bg-2 px-3.5 py-3">
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium text-fg-1">{label}</p>
        <p className="text-xs leading-relaxed text-fg-3">{hint}</p>
      </div>
      <Switch checked={checked} onCheckedChange={onChange} label={label} />
    </div>
  );
}

/** The database credentials and TLS. */
function Database({ access: a, err, onChange, lender, borrowed }: StepAccessProps) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const sharedError = err('loginFrom', t('servers.editor.sharedLogin.missing', { kind: t(`access.${a.loginFrom ?? 'sftp'}`) }));
  return (
    <>
      <SharedLoginToggle access={a} lender={lender} onChange={onChange} error={sharedError} />
      <PortUserFields
        port={a.port}
        user={borrowed ? borrowed.user : a.user}
        userReadOnly={a.loginFrom !== null}
        onPort={(port) => onChange({ port })}
        onUser={(user) => onChange({ user })}
        portError={err('port', t('servers.editor.errors.portRange'))}
        userError={err('user', t('servers.editor.errors.userRequired'))}
      />
      {a.loginFrom === null && (
        <PasswordField value={a.password} kept={a.hasSecret} error={err('password', t('servers.editor.errors.passwordRequired'))} onChange={(password) => onChange({ password })} />
      )}
      {a.kind === 'mongo' && (
        <Field label={ts('mongo.authSource')} hint={ts('mongo.authSourceHint')}>
          {({ id, describedBy }) => (
            <TextInput id={id} mono spellCheck={false} aria-describedby={describedBy} value={a.authSource} onChange={(e) => onChange({ authSource: e.target.value })} />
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
        {!tunnelOn(a.tunnel) && a.tls !== 'disabled' &&
          (a.certificate ? (
            <KeyStatus trusted text={t('servers.editor.dbCertTrusted', { fingerprint: shortFingerprint(a.certificate) })} />
          ) : (
            <p className="text-xs leading-relaxed text-fg-3">{t(a.tls === 'preferred' ? 'servers.editor.dbCertHintPreferred' : 'servers.editor.dbCertHintRequired')}</p>
          ))}
      </div>
      {a.kind === 'mongo' && <p className="text-xs leading-relaxed text-fg-3">{ts('mongo.toolsHint')}</p>}
      {a.kind === 'postgres' && <p className="text-xs leading-relaxed text-fg-3">{t('servers.editor.pgDumpHint')}</p>}
    </>
  );
}

/** "Probar": what is tested, the probe and, without a test, that it can be saved anyway. */
function Test({ access: a, draft, probe, tested, borrowed }: StepAccessProps) {
  const { t } = useTranslation();
  const host = draft.server.host.trim() || 'localhost';
  const user = (borrowed ? borrowed.user : a.user).trim();
  const target =
    a.kind === 'local'
      ? a.folder.trim() || t('serverPanel.thisComputer')
      : a.kind === 'docker' && a.docker.via === 'local'
        ? t('serverPanel.thisComputer')
        : isDatabase(a.kind) && tunnelOn(a.tunnel)
          ? `${user ? `${user}@` : ''}${a.tunnel.dbHost.trim() || (a.tunnel.mode === 'server' ? LOOPBACK : host)}:${a.port} · ${t('serverWizard.access.viaTunnel', { host: a.tunnel.mode === 'server' ? host : a.tunnel.host.trim() })}`
          : a.kind === 'sftp' && a.jump.enabled
            ? `${user ? `${user}@` : ''}${host}:${a.port} · ${t('serverWizard.access.viaBastion', { host: a.jump.host.trim() || '—' })}`
            : `${user ? `${user}@` : ''}${host}${a.kind === 'docker' ? '' : `:${a.port}`}`;
  return (
    <>
      {draft.sqlite && <Note>{t('serverWizard.access.sqliteNote')}</Note>}
      <p className="text-sm text-fg-2">
        {t('serverWizard.access.testTarget')} <span className="num text-fg-1">{target}</span>
      </p>
      {probe}
      {!tested && <p className="text-xs leading-relaxed text-fg-3">{t('serverWizard.access.untested')}</p>}
    </>
  );
}
