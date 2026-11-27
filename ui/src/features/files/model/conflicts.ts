/** The conflicts dialog of an upload: a choice per taken name, with "aplicar a todos". Pure. */
import type { ConflictChoice, UploadItemDto } from '@/lib/contracts-files';

export interface ConflictState {
  /** localPath → choice, for the items whose name is taken. */
  choices: Record<string, ConflictChoice>;
}

export function initialConflicts(items: readonly UploadItemDto[], fallback: ConflictChoice = 'keepBoth'): ConflictState {
  return { choices: Object.fromEntries(items.filter((i) => i.exists).map((i) => [i.localPath, fallback])) };
}

export function applyToAll(state: ConflictState, choice: ConflictChoice): ConflictState {
  return { choices: Object.fromEntries(Object.keys(state.choices).map((k) => [k, choice])) };
}

/** What `EnqueueUpload` receives: free names upload as they are. */
export function uploadItems(items: readonly UploadItemDto[], state: ConflictState): { localPath: string; conflict: ConflictChoice }[] {
  return items.map((i) => ({ localPath: i.localPath, conflict: i.exists ? (state.choices[i.localPath] ?? 'keepBoth') : 'overwrite' }));
}
