/**
 * The encryption of a destination being turned on (the *Cifrado* step of the wizard and
 * "Activar el cifrado" in its panel, SDD §14.4, §16.1): opt-in switch, the password twice with
 * its strength, the "contraseña perdida = copias perdidas" warning, "Recordar en el llavero"
 * (off) and the recovery sheet to confirm before going on.
 */
import { AlertTriangle, KeyRound } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Switch, TextInput } from '@/design-system/primitives';
import { FormField } from './FormField';
import { RecoverySheet } from './RecoverySheet';
import { StrengthMeter } from './StrengthMeter';
import { encryptionIssue, type EncryptionDraft } from '../model/crypto';

export function EncryptionForm({
  name,
  value,
  onChange,
  words,
  attempted,
  showToggle = true,
  askPrevious = false,
}: {
  name: string;
  value: EncryptionDraft;
  onChange: (next: EncryptionDraft) => void;
  words: string[] | undefined;
  attempted: boolean;
  showToggle?: boolean;
  /** The destination holds keys of an earlier activation: their password keeps them. */
  askPrevious?: boolean;
}) {
  const { t } = useTranslation('destinations');
  const set = (patch: Partial<EncryptionDraft>) => onChange({ ...value, ...patch });
  const issue = attempted ? encryptionIssue(value) : null;
  return (
    <div className="flex flex-col gap-4" data-testid="encryption-form">
      <p className="text-sm text-fg-2">{t('crypto.body')}</p>
      {showToggle && (
        <label className="flex items-center gap-3">
          <Switch checked={value.on} onCheckedChange={(on) => set({ on })} label={t('crypto.toggle')} />
          <span className="text-sm font-medium text-fg-1">{t('crypto.toggle')}</span>
        </label>
      )}
      {showToggle && !value.on && <p className="text-xs text-fg-3">{t('crypto.recommended')}</p>}
      {value.on && (
        <>
          <div className="grid grid-cols-2 gap-x-6 gap-y-3">
            <FormField label={t('crypto.password')}>
              <TextInput type="password" value={value.password} onChange={(e) => set({ password: e.target.value })} autoComplete="new-password" />
            </FormField>
            <FormField label={t('crypto.confirm')} error={issue === 'mismatch' ? t('crypto.mismatch') : null}>
              <TextInput type="password" value={value.confirm} onChange={(e) => set({ confirm: e.target.value })} autoComplete="new-password" />
            </FormField>
            <div className="col-span-2">
              <StrengthMeter password={value.password} />
            </div>
            {askPrevious && (
              <FormField label={t('crypto.previousPassword')} hint={t('crypto.previousHint')} className="col-span-2">
                <TextInput type="password" value={value.previousPassword} onChange={(e) => set({ previousPassword: e.target.value })} autoComplete="off" />
              </FormField>
            )}
          </div>
          <p className="flex items-start gap-2 rounded-md border border-warn/40 bg-[var(--tint-warn)] p-3 text-sm text-fg-1" role="note">
            <AlertTriangle size={15} aria-hidden className="mt-0.5 shrink-0 text-warn" />
            {t('crypto.lostWarning')}
          </p>
          <label className="flex items-start gap-3">
            <Switch checked={value.remember} onCheckedChange={(remember) => set({ remember })} label={t('crypto.remember')} />
            <span className="text-sm">
              <span className="flex items-center gap-1.5 font-medium text-fg-1">
                <KeyRound size={13} aria-hidden />
                {t('crypto.remember')}
              </span>
              <span className="block text-xs text-fg-3">{t('crypto.rememberHint')}</span>
            </span>
          </label>
          <RecoverySheet name={name} words={words} saved={value.saved} onSaved={(saved) => set({ saved })} />
          {issue && issue !== 'mismatch' && (
            <p role="alert" className="text-sm text-err">
              {issue === 'weak' ? t('crypto.strength.weak', { min: 12 }) : t('crypto.sheet.savedRequired')}
            </p>
          )}
        </>
      )}
    </div>
  );
}
