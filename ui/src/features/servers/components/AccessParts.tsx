/** Field groups shared by the accesses of the server editor (SSH login, password, port and user, host key). */
import { KeyRound, ShieldAlert, ShieldCheck } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, Segmented, Switch, TextInput } from '@/design-system/primitives';
import { usePickPrivateKey } from '@/lib/ipc-files';
import type { AccessForm } from '../model/form';

/**
 * «Usar el usuario y la contraseña de SFTP» (SDD §6.2): the access keeps a reference to the
 * login of another access of the server, not a copy. Shown when there is one to borrow (or the
 * access already borrows one).
 */
export function SharedLoginToggle({
  access: a,
  lender,
  onChange,
  error,
}: {
  access: AccessForm;
  /** The access it can borrow from (the form's SFTP with a password, or FTP). */
  lender: AccessForm | null;
  onChange: (patch: Partial<AccessForm>) => void;
  error: string | null;
}) {
  const { t } = useTranslation();
  const from = a.loginFrom ?? (lender?.kind === 'sftp' || lender?.kind === 'ftp' ? lender.kind : null);
  if (!from) return null;
  const kind = t(`access.${from}`);
  const label = t('servers.editor.sharedLogin.use', { kind });
  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border-1 bg-bg-1 px-3 py-2.5" data-testid="shared-login">
      <div className="flex items-center gap-2 text-sm text-fg-1">
        <Switch checked={a.loginFrom !== null} onCheckedChange={(on) => onChange({ loginFrom: on ? from : null })} label={label} />
        <span aria-hidden>{label}</span>
      </div>
      {a.loginFrom &&
        (error ? (
          <p role="alert" className="text-xs text-err">
            {error}
          </p>
        ) : (
          <p className="flex items-start gap-1.5 text-xs leading-relaxed text-fg-3">
            <KeyRound size={13} aria-hidden className="mt-px shrink-0" />
            {t('servers.editor.sharedLogin.on', { kind, user: lender?.user.trim() || '—' })}
          </p>
        ))}
    </div>
  );
}

/** A trusted / pending fingerprint line. */
export function KeyStatus({ trusted, text }: { trusted: boolean; text: string }) {
  return (
    <p className={trusted ? 'flex items-center gap-1.5 text-xs text-ok' : 'flex items-center gap-1.5 text-xs text-warn'}>
      {trusted ? <ShieldCheck size={13} aria-hidden /> : <ShieldAlert size={13} aria-hidden />}
      {text}
    </p>
  );
}

export interface SecretFieldsProps {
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
export function SshAuthFields({ auth, password, privateKeyPath, passphrase, kept, onChange, passwordError, keyPathError }: SecretFieldsProps) {
  const { t } = useTranslation();
  const pick = usePickPrivateKey();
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
        <>
          <div className="grid grid-cols-2 gap-3">
            <Field label={t('servers.editor.keyPath')} error={keyPathError}>
              {({ id, describedBy, invalid }) => (
                <div className="flex gap-2">
                  <TextInput
                    id={id}
                    mono
                    spellCheck={false}
                    className="flex-1"
                    aria-describedby={describedBy}
                    aria-invalid={invalid || undefined}
                    value={privateKeyPath}
                    onChange={(e) => onChange({ privateKeyPath: e.target.value })}
                  />
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={<KeyRound size={13} aria-hidden />}
                    disabled={pick.isPending}
                    onClick={() => {
                      void pick.mutateAsync().then((chosen) => chosen && onChange({ privateKeyPath: chosen }));
                    }}
                  >
                    {t('servers.editor.keyPick')}
                  </Button>
                </div>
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
          <p className="col-span-2 flex items-start gap-1.5 text-xs leading-relaxed text-fg-3">
            <KeyRound size={13} aria-hidden className="mt-px shrink-0" />
            {t('servers.editor.agentHint')}
          </p>
        </>
      )}
    </>
  );
}

export function PasswordField({ value, kept, error, onChange, label }: { value: string; kept: boolean; error: string | null; onChange: (v: string) => void; label?: string }) {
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

export function PortUserFields({
  port,
  user,
  onPort,
  onUser,
  portError,
  userError,
  portLabel,
  userLabel,
  hostField,
  userReadOnly = false,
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
  /** The user of the access it borrows the login from: shown, not edited. */
  userReadOnly?: boolean;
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
            readOnly={userReadOnly}
            className={userReadOnly ? 'text-fg-3' : undefined}
            onChange={(e) => onUser(e.target.value)}
          />
        )}
      </Field>
    </div>
  );
}

