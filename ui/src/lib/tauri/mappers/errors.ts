/** `IpcError { code, messageKey, details }` → the error codes the UI interprets (`lib/errors.ts`). */
import type { IpcError } from '@/bindings';
import { BackendError } from '@/lib/errors';

export function isIpcError(value: unknown): value is IpcError {
  return (
    typeof value === 'object' &&
    value !== null &&
    typeof (value as IpcError).code === 'string' &&
    typeof (value as IpcError).messageKey === 'string'
  );
}

/** `messageKey` of a `validation` error → UI code. */
const VALIDATION: Record<string, string> = {
  'errors.validation.serverHasPlans': 'server_has_plans',
  'errors.validation.accessInUse': 'access_in_use',
  'errors.validation.accessRequiredBy': 'access_required_by',
  'errors.validation.loginNotShareable': 'login_not_shareable',
  'errors.validation.accessNotFound': 'access_missing',
  'errors.validation.versionPinned': 'version_pinned',
  'errors.validation.versionDeleted': 'version_deleted',
  'errors.validation.scheduleTooFrequent': 'invalid_schedule',
  'errors.validation.nameAlreadyInUse': 'name_taken',
  'errors.validation.planDeleted': 'plan_not_found',
  'errors.validation.unsupportedImage': 'image_unsupported',
  'errors.validation.imageTooLarge': 'image_too_large',
  'errors.validation.gitNotConfirmed': 'git_not_confirmed',
  'errors.validation.gitReadOnly': 'git_read_only',
  // Destinations (SDD §6.11).
  'errors.validation.invalidTargets': 'invalid_targets',
  'errors.validation.destinationInUse': 'destination_in_use',
  'errors.validation.defaultDestination': 'default_destination',
  'errors.validation.destinationKindMismatch': 'destination_kind_mismatch',
  'errors.validation.primaryHasPendingCopies': 'primary_has_pending',
  'errors.validation.copyNotFound': 'copy_not_found',
  'errors.validation.whenConnectedNeedsVolume': 'when_connected_needs_volume',
  'errors.validation.sourceVolumeIsDestination': 'source_volume_is_destination',
  // Transfers (SDD §6.11.2).
  'errors.validation.invalidTransfer': 'invalid_transfer',
  'errors.validation.copyNotTransferred': 'copy_not_transferred',
  // Encryption (SDD §16.1).
  'errors.validation.weakPassword': 'weak_password',
  'errors.validation.encryptionState': 'encryption_state',
};

/** `not_found` details start with the entity: `plan '…' not found`. */
const NOT_FOUND: Record<string, string> = {
  plan: 'plan_not_found',
  server: 'server_not_found',
  version: 'version_not_found',
  run: 'run_not_found',
  image: 'image_not_found',
};

/** The UI code of an `IpcError`. */
export function uiErrorCode(error: IpcError): string {
  switch (error.code) {
    case 'validation': {
      const known = VALIDATION[error.messageKey];
      if (known) return known;
      if (/retention|keep|min_keep|gfs/i.test(error.details)) return 'invalid_retention';
      if (/schedule|cron|interval/i.test(error.details)) return 'invalid_schedule';
      if (/^invalid image/i.test(error.details)) return 'image_unsupported';
      if (/hook_secret/.test(error.details)) return 'hook_secret';
      if (/hook_access/.test(error.details)) return 'hook_access';
      if (/hook_/.test(error.details)) return 'invalid_hook';
      return 'invalid_input';
    }
    case 'not_found': {
      const entity = error.details.split(' ')[0] ?? '';
      return NOT_FOUND[entity] ?? 'not_found';
    }
    case 'no_handler':
      return 'internal';
    case 'connector':
      return /email_/.test(error.details) || /^errors\.connector\.email/.test(error.messageKey) ? 'email_failed' : 'connector';
    default:
      // already_running, plan_disabled, server_offline, name_taken, runs_active,
      // stale_version, connector, unavailable, repository, internal.
      return error.code;
  }
}

/** Any rejection of `invoke` → `BackendError` (an `Error` whose message is the UI code). */
export function toBackendError(error: unknown): Error {
  if (error instanceof BackendError) return error;
  if (isIpcError(error)) return new BackendError(uiErrorCode(error), error.messageKey, error.details);
  if (error instanceof Error) return new BackendError('internal', 'errors.internal', error.message);
  return new BackendError('internal', 'errors.internal', typeof error === 'string' ? error : JSON.stringify(error));
}
