/**
 * Pure helpers of the transfer wizard (SDD §6.11.2): the draft, the request it sends, what
 * blocks it and the progress of a transfer.
 */
import type { DestinationDto, DestinationTransferDto, TransferModeDto, TransferPreviewDto, TransferProgressDto, TransferRequest } from '@/lib/contracts-destinations';

export interface TransferDraft {
  toId: string;
  mode: TransferModeDto;
  /** `all` tasks or only `planIds`. */
  scope: 'all' | 'some';
  planIds: string[];
  /** "Usar el destino nuevo en las tareas" (on by default when moving). */
  retargetPlans: boolean;
  /** "Quitar el destino antiguo al terminar" (only when moving). */
  removeSource: boolean;
  /** The user confirmed that encrypted copies are stored in clear (SDD §6.11.2). */
  allowDecrypt?: boolean;
}

export const EMPTY_DRAFT: TransferDraft = { toId: '', mode: 'move', scope: 'all', planIds: [], retargetPlans: true, removeSource: false };

/** Changing the mode resets what only makes sense for it. */
export function withMode(draft: TransferDraft, mode: TransferModeDto): TransferDraft {
  return mode === 'move' ? { ...draft, mode, retargetPlans: true } : { ...draft, mode, retargetPlans: false, removeSource: false };
}

/** The destinations a transfer can go to: the others, enabled. */
export function transferTargets(list: readonly DestinationDto[], fromId: string): DestinationDto[] {
  return list.filter((d) => d.id !== fromId && d.enabled);
}

/** The scope sent to the backend (`undefined` = every task). */
export function draftPlanIds(draft: TransferDraft): string[] | undefined {
  return draft.scope === 'all' ? undefined : [...draft.planIds];
}

export function transferRequest(fromId: string, draft: TransferDraft): TransferRequest {
  const planIds = draftPlanIds(draft);
  return {
    fromId,
    toId: draft.toId,
    mode: draft.mode,
    ...(planIds ? { planIds } : {}),
    retargetPlans: draft.retargetPlans,
    removeSource: draft.mode === 'move' && draft.removeSource,
    ...(draft.allowDecrypt ? { allowDecrypt: true } : {}),
  };
}

/** Encrypted copies would go in clear and the user has not confirmed it yet. */
export function needsDecryptConfirmation(preview: Pick<TransferPreviewDto, 'decrypts'>, draft: Pick<TransferDraft, 'allowDecrypt'>): boolean {
  return preview.decrypts && draft.allowDecrypt !== true;
}

export type TransferIssue = 'sameLocation' | 'busy' | 'fromDisconnected' | 'toDisconnected' | 'doesNotFit' | 'noPlans';
export type TransferWarning = 'tooLarge' | 'decrypts' | 'nothingToCopy';

/** What stops the transfer from starting. */
export function transferIssues(preview: TransferPreviewDto, draft: TransferDraft): TransferIssue[] {
  const out: TransferIssue[] = [];
  if (preview.sameLocation) out.push('sameLocation');
  if (preview.busy) out.push('busy');
  if (!preview.fromConnected) out.push('fromDisconnected');
  if (!preview.toConnected) out.push('toDisconnected');
  if (!preview.fits) out.push('doesNotFit');
  if (draft.scope === 'some' && draft.planIds.length === 0) out.push('noPlans');
  return out;
}

/** What it warns about but lets start. */
export function transferWarnings(preview: TransferPreviewDto): TransferWarning[] {
  const out: TransferWarning[] = [];
  if (preview.tooLarge.length > 0) out.push('tooLarge');
  if (preview.decrypts) out.push('decrypts');
  if (preview.versions === 0) out.push('nothingToCopy');
  return out;
}

/** 0..1 of a transfer, from the live sample (if any) or its last saved state. */
export function transferFraction(t: Pick<DestinationTransferDto, 'bytesDone' | 'bytesTotal' | 'versionsTotal'>, live?: Pick<TransferProgressDto, 'bytesDone' | 'bytesTotal'>): number {
  const done = live?.bytesDone ?? t.bytesDone;
  const total = live?.bytesTotal ?? t.bytesTotal;
  if (total <= 0) return t.versionsTotal === 0 ? 1 : 0;
  return Math.min(1, Math.max(0, done / total));
}

/** Running now (not paused, not finished). */
export function isRunning(t: Pick<DestinationTransferDto, 'state'>): boolean {
  return t.state === 'queued' || t.state === 'copying' || t.state === 'retargeting' || t.state === 'cleaning';
}
