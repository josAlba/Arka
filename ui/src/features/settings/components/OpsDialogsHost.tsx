/** The dialogs of 2A-ops (export / import the configuration, rebuild the registry), mounted once at the root. */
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
