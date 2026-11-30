import type { TFunction } from 'i18next';

const KNOWN = [
  'plan_disabled',
  'server_offline',
  'already_running',
  'plan_not_found',
  'server_not_found',
  'version_not_found',
  'version_deleted',
  'version_pinned',
  'version_latest',
  'version_unavailable',
  'server_has_plans',
  'name_taken',
  'access_missing',
  'access_in_use',
  'access_required_by',
  'login_not_shareable',
  'invalid_schedule',
  'invalid_retention',
  'invalid_input',
  'run_not_found',
  'not_found',
  'runs_active',
  'stale_version',
  'connector',
  'unavailable',
  'access_not_saved',
  'unsupported',
  'repository',
  'internal',
  'image_unsupported',
  'image_too_large',
  'image_not_found',
  'insufficient_space',
  // Git on the servers (SDD §6.14).
  'git_not_confirmed',
  'git_read_only',
  'git_busy',
  // A measure of the space waits for the backup of the server.
  'server_busy',
  // Destinations (SDD §6.11).
  'invalid_targets',
  'destination_in_use',
  'host_key_unknown',
  'default_destination',
  'destination_kind_mismatch',
  'primary_has_pending',
  'copy_not_found',
  'when_connected_needs_volume',
  'source_volume_is_destination',
  // Transfers between destinations (SDD §6.11.2).
  'transfer_busy',
  'invalid_transfer',
  'copy_not_transferred',
  // Scripts before and after a copy, e-mail.
  'hook_secret',
  'hook_access',
  'invalid_hook',
  'email_failed',
  // Encryption per destination (SDD §16.1).
  'weak_password',
  'encryption_state',
  'wrong_password',
  'invalid_recovery_key',
  'destination_locked',
  'encryption_keys_missing',
  'decrypt_not_confirmed',
  // Restores (SDD §6.12).
  'restore_target_busy',
  'metadata_tampered',
] as const;

type Known = (typeof KNOWN)[number];

/**
 * A failed command, with the UI error code as its `message` (what `errorCode`
 * reads). The Tauri backend builds it from `IpcError { code, messageKey, details }`.
 */
export class BackendError extends Error {
  readonly code: string;
  readonly messageKey: string | undefined;
  /** Technical details (never secrets). */
  readonly details: string | undefined;

  constructor(code: string, messageKey?: string, details?: string) {
    super(code);
    this.name = 'BackendError';
    this.code = code;
    this.messageKey = messageKey;
    this.details = details;
  }
}

/** The error code a command failed with. */
export function errorCode(error: unknown): string {
  return error instanceof Error ? error.message : '';
}

/** Maps a command error code to a readable reason. */
export function errorText(t: TFunction, error: unknown): string {
  const code = errorCode(error);
  const known = KNOWN.find((k): k is Known => k === code);
  return known ? t(`toast.errors.${known}`) : t('toast.errors.unknown');
}

/** The destination to unlock when a command failed with `destination_locked` (SDD §16.1). */
export function lockedDestination(error: unknown): string | undefined {
  if (!(error instanceof BackendError) || error.code !== 'destination_locked') return undefined;
  return error.details?.trim() || undefined;
}
