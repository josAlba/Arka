/** The dialogs of the operations (SDD §9.5, §10.8: export / import the configuration, rebuild the registry), mounted once at the root. */
import { ExportConfigDialog } from './ExportConfigDialog';
import { ImportConfigDialog } from './ImportConfigDialog';
import { RebuildCatalogDialog } from './RebuildCatalogDialog';

export function OpsDialogsHost() {
  return (
    <>
      <ExportConfigDialog />
      <ImportConfigDialog />
      <RebuildCatalogDialog />
    </>
  );
}
