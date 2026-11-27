import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';

/** Current UI locale for Intl formatting. */
export function useLocale(): string {
  const { i18n } = useTranslation();
  return i18n.language === 'en' ? 'en' : 'es';
}

/** A clock that re-renders every `intervalMs` (relative times like "hace 2 h"). */
export function useNow(intervalMs = 30_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), intervalMs);
    return () => clearInterval(id);
  }, [intervalMs]);
  return now;
}
