/** Hierarchical table selection of a database source (tri-state). Pure. */
import type { CheckState } from '@/design-system/primitives/Checkbox';
import type { DraftAction } from '../hooks/useWizardDraft';
import type { WizardDraft } from './draft';

/** Tables of `db` included by the draft (all names when "all tables"). */
export function selectedTables(draft: Pick<WizardDraft, 'database' | 'allTables' | 'tables'>, db: string, allNames: readonly string[]): Set<string> {
  if (draft.database !== db) return new Set();
  return new Set(draft.allTables ? allNames : draft.tables);
}

export function dbCheckState(draft: Pick<WizardDraft, 'database' | 'allTables' | 'tables'>, db: string, tableCount: number): CheckState {
  if (draft.database !== db) return false;
  if (draft.allTables) return true;
  if (draft.tables.length === 0) return false;
  return draft.tables.length >= tableCount ? true : 'mixed';
}

/** Checking a database selects all its tables; unchecking clears them (and keeps it chosen). */
export function toggleDatabase(db: string, checked: boolean): DraftAction {
  return { type: 'tables', database: db, all: checked, tables: [] };
}

/** Checking a table of another database switches the selection to that database. */
export function toggleTable(
  draft: Pick<WizardDraft, 'database' | 'allTables' | 'tables'>,
  db: string,
  table: string,
  checked: boolean,
  allNames: readonly string[],
  tableCount: number,
): DraftAction {
  const current = selectedTables(draft, db, allNames);
  if (checked) current.add(table);
  else current.delete(table);
  const all = current.size >= tableCount && tableCount > 0;
  return { type: 'tables', database: db, all, tables: all ? [] : allNames.filter((n) => current.has(n)) };
}
