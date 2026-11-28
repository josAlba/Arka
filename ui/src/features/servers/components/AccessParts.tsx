/** Field groups shared by the accesses of the server editor (SSH login, password, port and user, host key). */
import { ShieldAlert, ShieldCheck } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Field, Segmented, TextInput } from '@/design-system/primitives';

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

