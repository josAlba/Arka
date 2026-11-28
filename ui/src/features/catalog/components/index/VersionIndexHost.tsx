/**
 * The version index views of the Registro (SDD §12.3), mounted once by the screen: search and
 * compare, and the report last so it opens on top of them (a search result opens its report).
 */
import { CompareDialog } from './CompareDialog';
import { FileSearchDialog } from './FileSearchDialog';
import { ReportDialog } from './ReportDialog';

export function VersionIndexHost() {
  return (
    <>
      <FileSearchDialog />
      <CompareDialog />
      <ReportDialog />
    </>
  );
}
