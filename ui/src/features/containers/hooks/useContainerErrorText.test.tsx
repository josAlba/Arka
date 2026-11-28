import { renderHook } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { BackendError } from '@/lib/errors';
import { containerErrorKind, useContainerErrorText } from './useContainerErrorText';

describe('container error text', () => {
  it('maps the backend IpcError codes and message keys', () => {
    expect(containerErrorKind(new BackendError('container_monitoring_off', 'errors.conflict.containerMonitoringOff'))).toBe('monitoringOff');
    expect(containerErrorKind(new BackendError('validation', 'errors.validation.containerActionNotConfirmed'))).toBe('notConfirmed');
    expect(containerErrorKind(new BackendError('validation', 'errors.validation.containerNotDatabase'))).toBe('notDatabase');
    expect(containerErrorKind(new BackendError('connector', undefined, "ERROR 1045 (28000): Access denied for user 'root'"))).toBe('dbAuth');
    expect(containerErrorKind(new BackendError('connector', undefined, 'FATAL:  password authentication failed for user "postgres"'))).toBe('dbAuth');
    expect(containerErrorKind(new BackendError('connector', undefined, 'Error response from daemon: is not running'))).toBeNull();
    expect(containerErrorKind(new BackendError('validation', 'errors.validation.other'))).toBeNull();
  });

  it('shows the engine message of other connector failures', () => {
    const { result } = renderHook(() => useContainerErrorText());
    expect(result.current(new BackendError('connector', undefined, 'ssh: handshake failed'))).toBe('ssh: handshake failed');
    expect(result.current(new BackendError('connector', undefined, 'Access denied'))).toBe('El usuario o la contraseña no son correctos para esta base de datos.');
    expect(result.current(new BackendError('not_found'))).not.toBe('');
  });
});
