/** The data explorer (SDD §14.13) over the generated `commands.*` / `events.*`. */
import { commands, events } from '@/bindings';
import type { ExplorerBackend } from '@/lib/contracts-explorer';
import type { Unsubscribe } from '@/lib/ipc';
import { toBackendError } from './mappers';
import {
  browseToBackend,
  explorerCellFromBackend,
  explorerExportFromBackend,
  explorerPreviewFromBackend,
  explorerProgressFromBackend,
  explorerQueryFromBackend,
  explorerRowsFromBackend,
  explorerSessionFromBackend,
  openExplorerToBackend,
} from './mappers/explorer';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriExplorer(subscribe: (listen: () => Promise<() => void>) => Unsubscribe): ExplorerBackend {
  return {
    previewDataExplorer: async (versionId) => explorerPreviewFromBackend(await call(commands.previewDataExplorer({ versionId }))),
    openDataExplorer: (req) => call(commands.openDataExplorer(openExplorerToBackend(req))),
    getDataExplorer: async (explorerId) => explorerSessionFromBackend(await call(commands.getDataExplorer(explorerId))),
    browseExplorerTable: async (req) => explorerRowsFromBackend(await call(commands.browseExplorerTable(browseToBackend(req)))),
    getExplorerCell: async (req) => explorerCellFromBackend(await call(commands.getExplorerCell(req))),
    runExplorerQuery: async (req) =>
      explorerQueryFromBackend(await call(commands.runExplorerQuery({ explorerId: req.explorerId, queryId: req.queryId, sql: req.sql, maxRows: req.maxRows ?? null }))),
    stopExplorerQuery: (explorerId, queryId) => call(commands.stopExplorerQuery(explorerId, queryId)),
    exportExplorerResult: async (req) => explorerExportFromBackend(await call(commands.exportExplorerResult(req))),
    closeDataExplorer: async (explorerId) => {
      await call(commands.closeDataExplorer(explorerId));
    },
    onExplorerProgress: (listener) => subscribe(() => events.explorerProgress.listen((e) => listener(explorerProgressFromBackend(e.payload)))),
  };
}
