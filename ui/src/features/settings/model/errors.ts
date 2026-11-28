/** Texts of the errors of the configuration commands (SDD §9.5). */
import type { TFunction } from 'i18next';
import { CONFIG_ERRORS } from '@/lib/contracts-ops';
import { errorCode, errorText } from '@/lib/errors';

/** A configuration error code → its text; other errors keep the generic one. */
export function configErrorText(t: TFunction, error: unknown): string {
  const code = errorCode(error);
  const known = CONFIG_ERRORS.find((c) => c === code);
  return known ? t(`ops.config.errors.${known}`) : t('ops.config.errors.unknown', { message: errorText(t, error) });
}
