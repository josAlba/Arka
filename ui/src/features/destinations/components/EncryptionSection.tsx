/**
 * The encryption of a destination in its panel (SDD §16.1): state (Cifrado · clave ab12…,
 * desbloqueado / bloqueado, recordado) and its actions — Activar (the same form as the
 * wizard), Desbloquear / Bloquear, Cambiar contraseña (current password or recovery key),
 * Rotar clave (new recovery sheet) and Desactivar (confirm).
 */
import { KeyRound, Lock, LockOpen, RefreshCw, ShieldCheck, ShieldOff } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, ConfirmDialog, Dialog, Segmented, Switch, TextInput } from '@/design-system/primitives';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { errorCode, errorText } from '@/lib/errors';
import {
  useChangeEncryptionPassword,
  useDisableEncryption,
  useEnableEncryption,
  useLockDestination,
  useRecoverySheet,
  useRotateEncryptionKey,
} from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { encryptionIssue, NO_ENCRYPTION, passwordAccepted, shortKey, type EncryptionDraft } from '../model/crypto';
import { useUnlockUi } from '../unlock';
import { EncryptionForm } from './EncryptionForm';
import { FormField } from './FormField';
import { RecoverySheet } from './RecoverySheet';
import { StrengthMeter } from './StrengthMeter';

type Open = 'enable' | 'change' | 'rotate' | 'disable' | null;

export function EncryptionSection({ destination: d }: { destination: DestinationDto }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const toast = useToasts((s) => s.push);
  const ask = useUnlockUi((s) => s.ask);
  const lock = useLockDestination();
  const [open, setOpen] = useState<Open>(null);
  const e = d.encryption;
  const fail = (err: unknown) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, err) }) });

  return (
    <section className="rounded-md border border-border-1 p-3 text-sm" data-testid="destination-encryption" data-encrypted={e ? 'true' : 'false'}>
      <div className="flex items-start gap-3">
        <span className={e ? 'text-ok' : 'text-fg-3'}>{e ? <ShieldCheck size={18} aria-hidden /> : <ShieldOff size={18} aria-hidden />}</span>
        <div className="min-w-0 flex-1">
          <p className="font-medium text-fg-1">{e ? t('crypto.state.on', { key: shortKey(e.keyId) }) : t('crypto.state.off')}</p>
          {e && (
            <ul className="mt-1 flex flex-col gap-0.5 text-xs text-fg-2">
              <li className="flex items-center gap-1.5" data-testid="encryption-lock-state" data-unlocked={e.unlocked ? 'true' : 'false'}>
                {e.unlocked ? <LockOpen size={12} aria-hidden /> : <Lock size={12} aria-hidden />}
                {e.unlocked ? t('crypto.state.unlocked') : t('crypto.state.locked')}
              </li>
              {e.remembered && (
                <li className="flex items-center gap-1.5">
                  <KeyRound size={12} aria-hidden />
                  {t('crypto.state.remembered')}
                </li>
              )}
              {e.previousKeys > 0 && <li>{t('crypto.state.previous', { count: e.previousKeys })}</li>}
            </ul>
          )}
          {!e && <p className="mt-1 text-xs text-fg-3">{t('crypto.body')}</p>}
        </div>
      </div>
      <div className="mt-3 flex flex-wrap gap-2">
        {!e && (
          <Button size="sm" variant="primary" icon={<Lock size={13} aria-hidden />} disabled={!d.mounted} onClick={() => setOpen('enable')} data-testid="encryption-enable">
            {t('crypto.actions.enable')}
          </Button>
        )}
        {e && !e.unlocked && (
          <Button size="sm" icon={<LockOpen size={13} aria-hidden />} disabled={!d.mounted} onClick={() => ask(d.id)} data-testid="encryption-unlock">
            {t('crypto.actions.unlock')}
          </Button>
        )}
        {e && (e.unlocked || e.remembered) && (
          <Button size="sm" icon={<Lock size={13} aria-hidden />} onClick={() => lock.mutate(d.id, { onSuccess: () => toast({ tone: 'ok', text: t('crypto.locked') }), onError: fail })}>
            {t('crypto.actions.lock')}
          </Button>
        )}
        {e && (
          <>
            <Button size="sm" icon={<KeyRound size={13} aria-hidden />} disabled={!d.mounted} onClick={() => setOpen('change')}>
              {t('crypto.actions.changePassword')}
            </Button>
            <Button size="sm" icon={<RefreshCw size={13} aria-hidden />} disabled={!d.mounted} onClick={() => setOpen('rotate')}>
              {t('crypto.actions.rotate')}
            </Button>
            <Button size="sm" variant="ghost" icon={<ShieldOff size={13} aria-hidden />} onClick={() => setOpen('disable')}>
              {t('crypto.actions.disable')}
            </Button>
          </>
        )}
      </div>
      <EnableDialog destination={d} open={open === 'enable'} onClose={() => setOpen(null)} />
      <ChangeDialog destination={d} open={open === 'change'} onClose={() => setOpen(null)} />
      <RotateDialog destination={d} open={open === 'rotate'} onClose={() => setOpen(null)} />
      <DisableDialog destination={d} open={open === 'disable'} onClose={() => setOpen(null)} />
    </section>
  );
}

function EnableDialog({ destination: d, open, onClose }: { destination: DestinationDto; open: boolean; onClose: () => void }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const toast = useToasts((s) => s.push);
  const enable = useEnableEncryption();
  const sheet = useRecoverySheet(open);
  const [draft, setDraft] = useState<EncryptionDraft>({ ...NO_ENCRYPTION, on: true });
  const [attempted, setAttempted] = useState(false);
  const [askPrevious, setAskPrevious] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [seen, setSeen] = useState(open);
  if (seen !== open) {
    setSeen(open);
    setDraft({ ...NO_ENCRYPTION, on: true });
    setAttempted(false);
    setAskPrevious(false);
    setError(null);
  }
  const submit = () => {
    setAttempted(true);
    if (encryptionIssue(draft) !== null || !sheet.data) return;
    enable.mutate(
      {
        id: d.id,
        password: draft.password,
        recoveryKey: sheet.data.words.join(' '),
        remember: draft.remember,
        ...(draft.previousPassword ? { previousPassword: draft.previousPassword } : {}),
      },
      {
        onSuccess: () => {
          toast({ tone: 'ok', text: t('crypto.enableDone', { name: d.name }) });
          onClose();
        },
        onError: (err) => {
          // Keys of an earlier activation: their password keeps them (SDD §16.1).
          if (errorCode(err) === 'wrong_password') setAskPrevious(true);
          setError(errorText(tr, err));
        },
      },
    );
  };
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('crypto.enableTitle', { name: d.name })}
      size="lg"
      modalLock
      footer={
        <div className="flex w-full items-center gap-2">
          {error && <p className="text-sm text-err" role="alert">{error}</p>}
          <Button className="ml-auto" variant="primary" icon={<Lock size={14} aria-hidden />} disabled={enable.isPending} onClick={submit} data-testid="encryption-enable-submit">
            {t('crypto.actions.enable')}
          </Button>
        </div>
      }
    >
      <EncryptionForm name={d.name} value={draft} onChange={setDraft} words={sheet.data?.words} attempted={attempted} showToggle={false} askPrevious={askPrevious} />
    </Dialog>
  );
}

function ChangeDialog({ destination: d, open, onClose }: { destination: DestinationDto; open: boolean; onClose: () => void }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const toast = useToasts((s) => s.push);
  const change = useChangeEncryptionPassword();
  const [mode, setMode] = useState<'password' | 'recovery'>('password');
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [confirm, setConfirm] = useState('');
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [seen, setSeen] = useState(open);
  if (seen !== open) {
    setSeen(open);
    setMode('password');
    setCurrent('');
    setNext('');
    setConfirm('');
    setRemember(false);
    setError(null);
  }
  const ready = current.trim() !== '' && passwordAccepted(next) && next === confirm;
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('crypto.changeTitle', { name: d.name })}
      size="md"
      footer={
        <div className="flex w-full items-center gap-2">
          {error && <p className="text-sm text-err" role="alert">{error}</p>}
          <Button
            className="ml-auto"
            variant="primary"
            disabled={!ready || change.isPending}
            onClick={() =>
              change.mutate(
                { id: d.id, current: mode === 'password' ? { password: current } : { recoveryKey: current }, newPassword: next, remember },
                {
                  onSuccess: () => {
                    toast({ tone: 'ok', text: t('crypto.changed') });
                    onClose();
                  },
                  onError: (err) => setError(errorText(tr, err)),
                },
              )
            }
          >
            {t('crypto.actions.changePassword')}
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-4">
        <FormField label={t('crypto.changeWith')}>
          <Segmented
            label={t('crypto.changeWith')}
            value={mode}
            onChange={setMode}
            options={[
              { value: 'password', label: t('crypto.withPassword') },
              { value: 'recovery', label: t('crypto.withRecovery') },
            ]}
          />
        </FormField>
        <FormField label={mode === 'password' ? t('crypto.withPassword') : t('unlock.recoveryKey')}>
          <TextInput type={mode === 'password' ? 'password' : 'text'} mono={mode === 'recovery'} value={current} onChange={(e) => setCurrent(e.target.value)} autoComplete="off" />
        </FormField>
        <FormField label={t('crypto.newPassword')}>
          <TextInput type="password" value={next} onChange={(e) => setNext(e.target.value)} autoComplete="new-password" />
        </FormField>
        <FormField label={t('crypto.confirm')} error={confirm && next !== confirm ? t('crypto.mismatch') : null}>
          <TextInput type="password" value={confirm} onChange={(e) => setConfirm(e.target.value)} autoComplete="new-password" />
        </FormField>
        <StrengthMeter password={next} />
        <label className="flex items-center gap-3 text-sm">
          <Switch checked={remember} onCheckedChange={setRemember} label={t('crypto.remember')} />
          {t('crypto.remember')}
        </label>
      </div>
    </Dialog>
  );
}

function RotateDialog({ destination: d, open, onClose }: { destination: DestinationDto; open: boolean; onClose: () => void }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const toast = useToasts((s) => s.push);
  const rotate = useRotateEncryptionKey();
  const sheet = useRecoverySheet(open);
  const [password, setPassword] = useState('');
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [seen, setSeen] = useState(open);
  if (seen !== open) {
    setSeen(open);
    setPassword('');
    setSaved(false);
    setError(null);
  }
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('crypto.rotateTitle', { name: d.name })}
      size="lg"
      modalLock
      footer={
        <div className="flex w-full items-center gap-2">
          {error && <p className="text-sm text-err" role="alert">{error}</p>}
          <Button
            className="ml-auto"
            variant="primary"
            disabled={!password || !saved || !sheet.data || rotate.isPending}
            onClick={() =>
              sheet.data &&
              rotate.mutate(
                { id: d.id, password, recoveryKey: sheet.data.words.join(' ') },
                {
                  onSuccess: () => {
                    toast({ tone: 'ok', text: t('crypto.rotated') });
                    onClose();
                  },
                  onError: (err) => setError(errorText(tr, err)),
                },
              )
            }
          >
            {t('crypto.actions.rotate')}
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-4">
        <p className="text-sm text-fg-2">{t('crypto.rotateBody')}</p>
        <FormField label={t('crypto.withPassword')}>
          <TextInput type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" />
        </FormField>
        <RecoverySheet name={d.name} words={sheet.data?.words} saved={saved} onSaved={setSaved} />
      </div>
    </Dialog>
  );
}

function DisableDialog({ destination: d, open, onClose }: { destination: DestinationDto; open: boolean; onClose: () => void }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const toast = useToasts((s) => s.push);
  const disable = useDisableEncryption();
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      title={t('crypto.disableTitle', { name: d.name })}
      confirmLabel={t('crypto.actions.disable')}
      pending={disable.isPending}
      onConfirm={() =>
        disable.mutate(d.id, {
          onSuccess: () => {
            toast({ tone: 'ok', text: t('crypto.disabled') });
            onClose();
          },
          onError: (err) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, err) }) }),
        })
      }
    >
      {t('crypto.disableBody')}
    </ConfirmDialog>
  );
}
