/** Readable reasons of the explorer's errors (the connector kind inside the details). Pure. */
import type { TFunction } from 'i18next';
import { BackendError, errorText } from '@/lib/errors';

export function fileErrorText(t: TFunction<'translation'>, tf: TFunction<'files'>, error: unknown): string {
  const details = error instanceof BackendError ? (error.details ?? '') : '';
  if (/\bConflict\b/.test(details)) return tf('errors.exists');
  if (/\bPermissionDenied\b/.test(details)) return tf('errors.permission');
  if (/\bNotFound\b/.test(details)) return tf('errors.notFound');
  if (/not empty/i.test(details)) return tf('errors.notEmpty');
  return errorText(t, error);
}
