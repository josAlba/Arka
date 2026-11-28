/** The strength of an encryption password (same scale as the domain: the backend checks it again). */
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { MIN_PASSWORD_CHARS, passwordStrength, strengthLabel } from '../model/crypto';

export function StrengthMeter({ password }: { password: string }) {
  const { t } = useTranslation('destinations');
  const score = passwordStrength(password);
  const label = strengthLabel(password);
  const tone = label === 'weak' ? 'bg-warn' : label === 'empty' ? 'bg-bg-1' : 'bg-ok';
  return (
    <div className="flex flex-col gap-1" data-testid="strength-meter" data-strength={label}>
      <div className="flex gap-1" aria-hidden>
        {[1, 2, 3, 4].map((i) => (
          <span key={i} className={cx('h-1.5 flex-1 rounded-full transition-colors', i <= score && label !== 'empty' ? tone : 'bg-border-1')} />
        ))}
      </div>
      <p className="text-xs text-fg-3" role="status">
        {t('crypto.strength.label')}: {t(`crypto.strength.${label}`, { min: MIN_PASSWORD_CHARS })}
      </p>
    </div>
  );
}
