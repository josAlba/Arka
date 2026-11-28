/**
 * A readable, actionable reason for a failed container command (RF-32, RF-33), from the
 * backend's `IpcError { code, messageKey, details }`.
 */
import { useCallback } from 'react';
import { useTranslation } from 'react-i18next';
import { BackendError, errorCode, errorText } from '@/lib/errors';

export type ContainerErrorKind = 'monitoringOff' | 'notConfirmed' | 'notDatabase' | 'dbAuth';

/** Engine messages of a rejected login (MySQL "Access denied", PostgreSQL "password authentication failed"). */
const AUTH = /auth|denied|password/i;

/** What a container error means, when it has its own text (`containers:errors.*`). */
export function containerErrorKind(error: unknown): ContainerErrorKind | null {
  const code = errorCode(error);
  const key = error instanceof BackendError ? (error.messageKey ?? '') : '';
  if (code === 'container_monitoring_off' || key.endsWith('containerMonitoringOff')) return 'monitoringOff';
  if (key.endsWith('containerActionNotConfirmed')) return 'notConfirmed';
  if (key.endsWith('containerNotDatabase')) return 'notDatabase';
  if (code === 'connector' && error instanceof BackendError && error.details && AUTH.test(error.details)) return 'dbAuth';
  return null;
}

export function useContainerErrorText(): (error: unknown) => string {
  const { t } = useTranslation('containers');
  const { t: tg } = useTranslation();
  return useCallback(
    (error: unknown) => {
      const kind = containerErrorKind(error);
      if (kind) return t(`errors.${kind}`);
      // Docker's or SSH's own message is more precise than a generic reason.
      if (error instanceof BackendError && error.details && (errorCode(error) === 'connector' || errorText(tg, error) === tg('toast.errors.unknown'))) {
        return error.details;
      }
      return errorText(tg, error);
    },
    [t, tg],
  );
}
