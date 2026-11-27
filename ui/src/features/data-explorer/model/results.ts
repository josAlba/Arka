/** The columns of a SQL result for the sheet. */
import type { ExplorerQueryResultDto } from '@/lib/contracts-explorer';
import type { GridColumn } from '../components/Grid';

/** The columns of a result: the kind the backend gave, or the one of the first value. */
export function resultColumns(result: ExplorerQueryResultDto): GridColumn[] {
  return result.columns.map((c, i) => {
    if (c.kind) return { name: c.name, kind: c.kind };
    const cell = result.rows.map((r) => r.cells[i]).find((x) => x && x.kind !== 'null');
    const kind = cell?.kind === 'integer' ? 'integer' : cell?.kind === 'real' ? 'real' : cell?.kind === 'blob' ? 'binary' : cell?.kind === 'text' ? 'text' : undefined;
    return kind ? { name: c.name, kind } : { name: c.name };
  });
}
