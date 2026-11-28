/**
 * 2B-dest over the generated `commands.*` (SDD §9.2, §9.3 Storage): the destinations, the
 * volumes and the synchronizer. `null` → absent, like every contract.
 */
import { commands, events } from '@/bindings';
import type { AccessInput, DestinationDraftInput, DestinationLocationInput } from '@/bindings';
import type {
  DeliveryProgressDto,
  DestinationDraft,
  DestinationLocationDraft,
  DestinationsBackend,
  RemoteAccessDraft,
  TransferProgressDto,
} from '@/lib/contracts-destinations';
import { dropNulls } from './mappers/common';
import { toBackendError } from './mappers';

async function call<T>(promise: Promise<T>): Promise<T> {
  try {
    return await promise;
  } catch (error) {
    throw toBackendError(error);
  }
}

export function remoteAccessToBackend(a: RemoteAccessDraft): AccessInput {
  if (a.kind === 'sftp') {
    return { kind: 'sftp', port: a.port ?? null, user: a.user, auth: { method: 'password', password: a.password ?? null } };
  }
  return { kind: 'ftp', port: a.port ?? null, user: a.user, password: a.password ?? null, security: a.security ?? null };
}

export function locationToBackend(l: DestinationLocationDraft): DestinationLocationInput {
  switch (l.type) {
    case 'thisMac':
      return { type: 'thisMac' };
    case 'volume':
      return { type: 'volume', volumeUuid: l.volumeUuid, root: l.root, share: l.share ?? null };
    case 'remote':
      return { type: 'remote', host: l.host.trim(), access: remoteAccessToBackend(l.access), root: l.root, hostKey: l.hostKey ?? null };
  }
}

export function draftToBackend(d: DestinationDraft): DestinationDraftInput {
  return { kind: d.kind, location: locationToBackend(d.location) };
}

type Target = { destinationId: string } | { draft: DestinationDraft };

function targetArgs(t: Target): [string | null, DestinationDraftInput | null] {
  return 'destinationId' in t ? [t.destinationId, null] : [null, draftToBackend(t.draft)];
}

export function createTauriDestinations(): DestinationsBackend {
  return {
    listDestinations: async () => (await call(commands.listDestinations())).map((d) => dropNulls(d)),
    getDestinationDetail: async (id) => dropNulls(await call(commands.getDestinationDetail(id))),
    detectVolumes: async () => (await call(commands.detectVolumes())).map((v) => dropNulls(v)),
    browseDestination: async (target, path) => {
      const [id, draft] = targetArgs(target);
      return dropNulls(await call(commands.browseDestination(id, draft, path)));
    },
    locateVolume: async (path) => dropNulls(await call(commands.locateVolume(path))),
    addDestination: (name, draft) => call(commands.addDestination(name.trim(), draft.kind, locationToBackend(draft.location))),
    updateDestination: async (id, name, kind, location) => {
      await call(commands.updateDestination(id, name.trim(), kind, location ? locationToBackend(location) : null));
    },
    removeDestination: async (id) => {
      await call(commands.removeDestination(id));
    },
    testDestination: async (target) => {
      const [id, draft] = targetArgs(target);
      return dropNulls(await call(commands.testDestination(id, draft)));
    },
    trustDestinationHostKey: async (id, fingerprint) => {
      await call(commands.trustDestinationHostKey(id, fingerprint));
    },
    moveDestinationRoot: (id, root) => call(commands.moveDestinationRoot(id, root)),
    ejectDestination: async (id) => dropNulls(await call(commands.ejectDestination(id))),
    ejectVolume: async (target) =>
      dropNulls(await call(commands.ejectVolume('volumeUuid' in target ? target.volumeUuid : null, 'planId' in target ? target.planId : null))),
    deliverPendingCopies: (id) => call(commands.deliverPendingCopies(id ?? null)),
    previewDestinationTransfer: async (r) => dropNulls(await call(commands.previewDestinationTransfer(r.fromId, r.toId, r.mode, r.planIds ?? null))),
    transferDestination: (r) => call(commands.transferDestination(r.fromId, r.toId, r.mode, r.planIds ?? null, r.retargetPlans, r.removeSource)),
    resumeDestinationTransfer: async (id) => {
      await call(commands.resumeDestinationTransfer(id));
    },
    cancelDestinationTransfer: async (id) => {
      await call(commands.cancelDestinationTransfer(id));
    },
    getDestinationTransfer: async (id) => dropNulls(await call(commands.getDestinationTransfer(id))),
    listDestinationTransfers: async (openOnly) => (await call(commands.listDestinationTransfers(openOnly))).map((t) => dropNulls(t)),
    setDestinationQuota: async (id, quota) => {
      await call(commands.setDestinationQuota(id, quota ?? null));
    },
    previewDestinationQuota: async (id, quota) => dropNulls(await call(commands.previewDestinationQuota(id, quota))),
    onTransferProgress: (listener) => {
      let unlisten: (() => void) | null = null;
      let stopped = false;
      void events.transferProgress
        .listen((e) => listener(e.payload.map((p) => dropNulls(p)) as TransferProgressDto[]))
        .then((u) => {
          if (stopped) u();
          else unlisten = u;
        });
      return () => {
        stopped = true;
        unlisten?.();
      };
    },
    onDestinationProgress: (listener) => {
      let unlisten: (() => void) | null = null;
      let stopped = false;
      void events.destinationProgress
        .listen((e) => listener(e.payload.map((p) => dropNulls(p)) as DeliveryProgressDto[]))
        .then((u) => {
          if (stopped) u();
          else unlisten = u;
        });
      return () => {
        stopped = true;
        unlisten?.();
      };
    },
  };
}
