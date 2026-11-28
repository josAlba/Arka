/**
 * 2B-dest (SDD §6.11, §9.2, §9.3 Storage, §10.6, §14.3 "Destinos", §14.4): the destinations
 * where versions are kept, the volumes of this computer and the copies of each version. Same
 * shapes as the generated bindings (`ListDestinations`, `GetDestinationDetail`,
 * `DetectVolumes`, …); the mock builds them too.
 */
import type * as B from '@/bindings';
import type { NoNulls } from './tauri/mappers/common';

/** The bindings without `null` (absent instead), like every contract of the UI. */
export type DeliveryProgressDto = NoNulls<B.DeliveryProgressDto>;
export type DeliveryRequestDto = NoNulls<B.DeliveryRequestDto>;
export type DestinationDetailDto = NoNulls<B.DestinationDetailDto>;
export type DestinationDto = NoNulls<B.DestinationDto>;
export type DestinationEntryDto = NoNulls<B.DestinationEntryDto>;
export type DestinationGroupDto = NoNulls<B.DestinationGroupDto>;
export type DestinationKindDto = NoNulls<B.DestinationKindDto>;
export type DestinationListingDto = NoNulls<B.DestinationListingDto>;
export type DestinationLocationDto = NoNulls<B.DestinationLocationDto>;
export type DestinationPlanUsageDto = NoNulls<B.DestinationPlanUsageDto>;
export type DestinationStatusDto = NoNulls<B.DestinationStatusDto>;
export type DestinationTestDto = NoNulls<B.DestinationTestDto>;
export type EjectReportDto = NoNulls<B.EjectReportDto>;
export type MoveRootReportDto = NoNulls<B.MoveRootReportDto>;
export type PendingCopyDto = NoNulls<B.PendingCopyDto>;
export type VersionCopyDto = NoNulls<B.VersionCopyDto>;
export type VolumeDto = NoNulls<B.VolumeDto>;
export type VolumeKindDto = NoNulls<B.VolumeKindDto>;
export type VolumeLocationDto = NoNulls<B.VolumeLocationDto>;
export type DestinationQuotaDto = NoNulls<B.DestinationQuotaDto>;
export type QuotaPolicyDto = NoNulls<B.QuotaPolicyDto>;
export type QuotaPreviewDto = NoNulls<B.QuotaPreviewDto>;
export type QuotaPlanDto = NoNulls<B.QuotaPlanDto>;
export type TransferVersionDto = NoNulls<B.TransferVersionDto>;
export type TransferModeDto = NoNulls<B.TransferModeDto>;
export type TransferStateDto = NoNulls<B.TransferStateDto>;
export type DestinationTransferDto = NoNulls<B.DestinationTransferDto>;
export type TransferProgressDto = NoNulls<B.TransferProgressDto>;
export type TransferPlanChangeDto = NoNulls<B.TransferPlanChangeDto>;
export type TransferPreviewDto = NoNulls<B.TransferPreviewDto>;

/** What the transfer wizard sends (SDD §6.11.2). */
export interface TransferRequest {
  fromId: string;
  toId: string;
  mode: TransferModeDto;
  /** `undefined`: every task. */
  planIds?: string[];
  retargetPlans: boolean;
  removeSource: boolean;
}

/** The id of the default destination (*Este Mac*), fixed in the backend. */
export const THIS_MAC_DESTINATION = '00000000-0000-7000-8000-000000000001';

/** The SFTP or FTP access of a remote destination, as typed in the wizard. */
export type RemoteAccessDraft =
  | { kind: 'sftp'; port?: number; user: string; password?: string }
  | { kind: 'ftp'; port?: number; user: string; password?: string; security?: 'plain' | 'explicitTls' | 'implicitTls' };

/** Where a destination keeps its versions, as typed in the wizard. */
export type DestinationLocationDraft =
  | { type: 'thisMac' }
  | { type: 'volume'; volumeUuid: string; root: string; share?: string }
  /** `hostKey`: the SSH key (or FTPS certificate) the user confirmed after a test (TOFU). */
  | { type: 'remote'; host: string; access: RemoteAccessDraft; root: string; hostKey?: string };

/** A destination being created (test, browse). */
export interface DestinationDraft {
  kind: DestinationKindDto;
  location: DestinationLocationDraft;
}

/** The destinations port of the `Backend`. */
export interface DestinationsBackend {
  /** `ListDestinations`: Este Mac first. */
  listDestinations(): Promise<DestinationDto[]>;
  /** `GetDestinationDetail`. */
  getDestinationDetail(destinationId: string): Promise<DestinationDetailDto>;
  /** `DetectVolumes`: the mounted volumes, with the destination that uses each one. */
  detectVolumes(): Promise<VolumeDto[]>;
  /** `BrowseDestination`: a stored destination or a draft. */
  browseDestination(target: { destinationId: string } | { draft: DestinationDraft }, path: string): Promise<DestinationListingDto>;
  /** `LocateVolume`: is a folder on a removable volume? */
  locateVolume(path: string): Promise<VolumeLocationDto>;
  /** `AddDestination` → its id. */
  addDestination(name: string, draft: DestinationDraft): Promise<string>;
  /** `UpdateDestination` (the root moves with `moveDestinationRoot`). */
  updateDestination(destinationId: string, name: string, kind: DestinationKindDto, location?: DestinationLocationDraft): Promise<void>;
  /** `RemoveDestination`: fails while a task uses it. */
  removeDestination(destinationId: string): Promise<void>;
  /** `TestDestination` ("Probar"). */
  testDestination(target: { destinationId: string } | { draft: DestinationDraft }): Promise<DestinationTestDto>;
  /** Trusts the host key (or certificate) a test of a saved destination presented (TOFU). */
  trustDestinationHostKey(destinationId: string, fingerprint: string): Promise<void>;
  /** `MoveDestinationRoot`. */
  moveDestinationRoot(destinationId: string, root: string): Promise<MoveRootReportDto>;
  /** `EjectDestination` ("Expulsar"). */
  ejectDestination(destinationId: string): Promise<EjectReportDto>;
  /** `EjectVolume` («Ya puedes expulsarlo»): by plan (its source volume) or by UUID. */
  ejectVolume(target: { planId: string } | { volumeUuid: string }): Promise<EjectReportDto>;
  /** `DeliverPendingCopies` ("Entregar ahora"); `undefined` = every destination. */
  deliverPendingCopies(destinationId?: string): Promise<DeliveryRequestDto>;
  /** `destination://progress`: the deliveries of the synchronizer in flight. */
  onDestinationProgress(listener: (progress: DeliveryProgressDto[]) => void): () => void;
  /** `PreviewDestinationTransfer`: the summary of the transfer wizard. */
  previewDestinationTransfer(request: Omit<TransferRequest, 'retargetPlans' | 'removeSource'>): Promise<TransferPreviewDto>;
  /** `TransferDestination` → the id of the transfer. */
  transferDestination(request: TransferRequest): Promise<string>;
  /** `ResumeDestinationTransfer` ("Reanudar"). */
  resumeDestinationTransfer(transferId: string): Promise<void>;
  /** `CancelDestinationTransfer`. */
  cancelDestinationTransfer(transferId: string): Promise<void>;
  /** `GetDestinationTransfer`. */
  getDestinationTransfer(transferId: string): Promise<DestinationTransferDto>;
  /** `ListDestinationTransfers` (the open ones with `openOnly`). */
  listDestinationTransfers(openOnly: boolean): Promise<DestinationTransferDto[]>;
  /** `SetDestinationQuota`: `undefined` removes the maximum. */
  setDestinationQuota(destinationId: string, quota?: DestinationQuotaDto): Promise<void>;
  /** `PreviewDestinationQuota`. */
  previewDestinationQuota(destinationId: string, quota: DestinationQuotaDto): Promise<QuotaPreviewDto>;
  /** `transfer://progress`: the transfers in flight. */
  onTransferProgress(listener: (progress: TransferProgressDto[]) => void): () => void;
}
