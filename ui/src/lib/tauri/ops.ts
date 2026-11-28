/**
 * The operations part (SDD §10.8) of the Tauri `Backend` over the generated bindings: notifications
 * and the webhook, the verification of the versions, `RebuildCatalog` and the
 * configuration XML (SDD §9.5, §10.8).
 */
import type { UnlistenFn } from '@tauri-apps/api/event';
import { commands, events } from '@/bindings';
import type { Backend, Unsubscribe } from '@/lib/ipc';
import {
  appNavigateFromBackend,
  appNotificationFromBackend,
  exportConfigFromBackend,
  exportConfigToBackend,
  importConfigToBackend,
  importPreviewFromBackend,
  importResultFromBackend,
  integrityFromBackend,
  rebuildPreviewFromBackend,
  rebuildResultFromBackend,
  webhookTestFromBackend,
} from './mappers/ops';

type Call = <T>(promise: Promise<T>) => Promise<T>;
type Subscribe = (listen: () => Promise<UnlistenFn>) => Unsubscribe;

type OpsBackend = Pick<
  Backend,
  | 'setWebhook'
  | 'testWebhook'
  | 'verifyVersion'
  | 'startVerification'
  | 'previewRebuildCatalog'
  | 'rebuildCatalog'
  | 'exportConfig'
  | 'previewImport'
  | 'importConfig'
  | 'onAppNotification'
  | 'onAppNavigate'
>;

export function createTauriOps(call: Call, subscribe: Subscribe): OpsBackend {
  return {
    setWebhook: async (url) => {
      await call(commands.setWebhook(url));
    },
    testWebhook: async (url) => webhookTestFromBackend(await call(commands.testWebhook(url))),
    verifyVersion: async (versionId) => integrityFromBackend(await call(commands.verifyVersion(versionId))),
    startVerification: () => call(commands.startVerification()),
    previewRebuildCatalog: async () => rebuildPreviewFromBackend(await call(commands.previewRebuildCatalog())),
    rebuildCatalog: async () => rebuildResultFromBackend(await call(commands.rebuildCatalog())),
    exportConfig: async (req) => exportConfigFromBackend(await call(commands.exportConfig(exportConfigToBackend(req)))),
    previewImport: async (xml, password) => importPreviewFromBackend(await call(commands.previewImport({ xml, password }))),
    importConfig: async (req) => importResultFromBackend(await call(commands.importConfig(importConfigToBackend(req)))),
    onAppNotification: (listener) =>
      subscribe(() =>
        events.appNotification.listen((e) => {
          const payload = appNotificationFromBackend(e.payload);
          if (payload) listener(payload);
        }),
      ),
    onAppNavigate: (listener) =>
      subscribe(() =>
        events.appNavigate.listen((e) => {
          const payload = appNavigateFromBackend(e.payload);
          if (payload) listener(payload);
        }),
      ),
  };
}
