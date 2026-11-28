/** The copies of a version (SDD §8.1 "Copias"): their states and when the registry shows them. */
import type { Tone } from '@/design-system/tone';
import type { VersionCopyDto } from '@/lib/contracts-destinations';

export const COPY_STATES = ['pending', 'available', 'missing', 'corrupt', 'failed', 'deleted'] as const;
export type CopyState = (typeof COPY_STATES)[number];

export function copyState(raw: string): CopyState {
  return (COPY_STATES as readonly string[]).includes(raw) ? (raw as CopyState) : 'failed'; // checked by includes
}

export const COPY_TONE: Record<CopyState, Tone> = {
  available: 'ok',
  pending: 'info',
  missing: 'warn',
  corrupt: 'err',
  failed: 'err',
  deleted: 'off',
};

/** Copies worth showing: more than the single copy on Este Mac. */
export function showsCopies(copies: readonly VersionCopyDto[] | undefined): copies is VersionCopyDto[] {
  return (copies?.length ?? 0) > 1;
}

