/**
 * The discreet warning of copies without encryption on a medium that can get lost (SDD
 * §16.2.5): pen drives, external disks, NAS and servers. It can be dismissed (remembered on
 * this computer) and offers to encrypt.
 */
import { LockOpen, X } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { warnsUnencrypted } from '../model/crypto';

const KEY = 'arka.unencryptedDismissed';

function dismissed(): string[] {
  try {
    const raw = globalThis.localStorage?.getItem(KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

export function UnencryptedWarning({ destination: d, onEncrypt }: { destination: DestinationDto; onEncrypt?: () => void }) {
  const { t } = useTranslation('destinations');
  const [hidden, setHidden] = useState(() => dismissed().includes(d.id));
  if (hidden || !warnsUnencrypted(d)) return null;
  const dismiss = () => {
    try {
      globalThis.localStorage?.setItem(KEY, JSON.stringify([...dismissed(), d.id]));
    } catch {
      // ignore unavailable storage
    }
    setHidden(true);
  };
  return (
    <p className="flex items-center gap-2 rounded-md border border-border-1 bg-bg-1 px-3 py-2 text-xs text-fg-2" data-testid="unencrypted-warning">
      <LockOpen size={13} aria-hidden className="shrink-0 text-fg-3" />
      <span className="min-w-0 flex-1">{t('crypto.unencrypted')}</span>
      {onEncrypt && (
        <button type="button" className="text-info underline-offset-2 hover:underline" onClick={onEncrypt}>
          {t('crypto.unencryptedAction')}
        </button>
      )}
      <button type="button" aria-label={t('crypto.dismiss')} title={t('crypto.dismiss')} className="rounded-sm p-0.5 text-fg-3 hover:text-fg-1" onClick={dismiss}>
        <X size={12} aria-hidden />
      </button>
    </p>
  );
}
