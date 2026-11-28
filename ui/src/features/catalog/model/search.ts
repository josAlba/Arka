/** Request of "Buscar fichero en todas las versiones" from what the user typed. Pure. */
import type { SearchFilesRequestDto } from '@/lib/contracts';
import type { FileSearchContext } from '../store';

export type SearchMode = 'text' | 'glob';
export type SearchScope = 'all' | 'plan' | 'server';

/** Most matches asked for (the backend answers `truncated` beyond it). */
export const SEARCH_LIMIT = 200;

/** Braces must close (`{a,b}`); everything else is a valid glob. */
export function globIsValid(glob: string): boolean {
  let depth = 0;
  for (const ch of glob) {
    if (ch === '{') depth++;
    if (ch === '}' && --depth < 0) return false;
  }
  return depth === 0;
}

/** `null` = nothing to search yet (empty, a single character, or an invalid pattern). */
export function buildSearch(text: string, mode: SearchMode, scope: SearchScope, context: FileSearchContext): SearchFilesRequestDto | null {
  const q = text.trim();
  if (q.length === 0 || (mode === 'text' && q.length < 2) || (mode === 'glob' && !globIsValid(q))) return null;
  return {
    ...(mode === 'glob' ? { glob: q } : { query: q }),
    ...(scope === 'plan' && context.planId ? { planId: context.planId } : {}),
    ...(scope === 'server' && context.serverId ? { serverId: context.serverId } : {}),
    limit: SEARCH_LIMIT,
  };
}
