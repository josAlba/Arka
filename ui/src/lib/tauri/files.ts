/**
 * The server file explorer (SDD §14.12) over the generated `commands.*` / `events.*`. The DTOs
 * of the backend have the shapes of `contracts-files.ts` (names prefixed `Fs`); absent
 * optional fields come as `null`, which `dropNulls` removes.
 */
import { commands, events } from '@/bindings';
import type { FilesBackend } from '@/lib/contracts-files';
import type { Unsubscribe } from '@/lib/ipc';
import { dropNulls, toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function createTauriFiles(subscribe: (listen: () => Promise<() => void>) => Unsubscribe): FilesBackend {
  return {
    getFileExplorer: async (serverId) => dropNulls(await call(commands.getFileExplorer({ serverId, access: null }))),
    listRemoteDir: async (req) => dropNulls(await call(commands.listRemoteDir(req))),
    createRemoteFolder: (req) => call(commands.createRemoteFolder(req)),
    renameRemotePath: (req) => call(commands.renameRemotePath(req)),
    previewDelete: async (req) => dropNulls(await call(commands.previewDelete(req))),
    deleteRemotePaths: (req) => call(commands.deleteRemotePaths(req)),
    openTextFile: async (req) => dropNulls(await call(commands.openTextFile(req))),
    saveTextFile: async (req) => dropNulls(await call(commands.saveTextFile({ ...req, expected: req.expected ? { ...req.expected, modifiedAt: req.expected.modifiedAt ?? null } : null }))),
    writeIgnoreFile: async (req) =>
      dropNulls(
        await call(
          commands.writeIgnoreFile({
            serverId: req.serverId,
            access: req.access,
            dir: req.dir,
            content: req.content,
            expected: req.expected ? { ...req.expected, modifiedAt: req.expected.modifiedAt ?? null } : null,
            force: req.force ?? false,
          }),
        ),
      ),
    previewUpload: async (req) => dropNulls(await call(commands.previewUpload(req))),
    enqueueUpload: (req) => call(commands.enqueueUpload(req)),
    pickDownloadFolder: () => call(commands.pickDownloadFolder()),
    pickPrivateKey: () => call(commands.pickPrivateKey()),
    pickUploadFiles: () => call(commands.pickUploadFiles()),
    enqueueDownload: (req) => call(commands.enqueueDownload(req)),
    listTransfers: async () => dropNulls(await call(commands.listTransfers())),
    cancelTransfer: async (transferId) => {
      await call(commands.cancelTransfer(transferId));
    },
    retryTransfer: async (transferId) => {
      await call(commands.retryTransfer(transferId));
    },
    clearTransfers: async () => {
      await call(commands.clearTransfers());
    },
    getFileVersions: async (req) => dropNulls(await call(commands.getFileVersions(req))),
    readVersionFile: async (req) => dropNulls(await call(commands.readVersionFile(req))),
    onTransfers: (listener) => subscribe(() => events.filesTransfers.listen((e) => listener(dropNulls(e.payload)))),
  };
}
