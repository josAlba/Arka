/**
 * Destinations (SDD §6.11, §9.2, §9.3 Storage, §10.6, §14.3 "Destinos", §14.4): the destinations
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
export type VersionRepairDto = B.VersionRepairDto;
export type VolumeDto = NoNulls<B.VolumeDto>;
/** The fields of a volume the schematic graph needs (its free space changes all the time). */
export type SchematicVolume = Pick<
  VolumeDto,
  | 'uuid'
  | 'name'
  | 'mountPoint'
  | 'kind'
  | 'suggestedKind'
  | 'fileSystem'
  | 'totalBytes'
  | 'readOnly'
  | 'isSystem'
  | 'destinationId'
>;
export type VolumeKindDto = NoNulls<B.VolumeKindDto>;
export type VolumeLocationDto = NoNulls<B.VolumeLocationDto>;
export type S3ProviderDto = NoNulls<B.S3ProviderDto>;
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
// Encryption and speed (SDD §6.11.1, §16.1, §16.2).
export type DestinationEncryptionDto = NoNulls<B.DestinationEncryptionDto>;
export type DestinationSpeedDto = NoNulls<B.DestinationSpeedDto>;
export type SpeedTierDto = NoNulls<B.SpeedTierDto>;
export type RecoveryKeyDto = NoNulls<B.RecoveryKeyDto>;
export type DestinationAdviceDto = NoNulls<B.DestinationAdviceDto>;
export type DestinationEstimateDto = NoNulls<B.DestinationEstimateDto>;
export type RecoverySourceDto = NoNulls<B.RecoverySourceDto>;
export type RecoverySnapshotDto = NoNulls<B.RecoverySnapshotDto>;

/** What opens the keys of an encrypted destination: its password or the recovery key. */
export type Credential = { password: string } | { recoveryKey: string };

/** The source "Recuperar desde mis copias" opens (SDD §16.2). */
export type RecoverySourceInput = { destinationId: string } | { volumeUuid: string; root: string; kind?: DestinationKindDto };

/** What the transfer wizard sends (SDD §6.11.2). */
export interface TransferRequest {
  fromId: string;
  toId: string;
  mode: TransferModeDto;
  /** `undefined`: every task. */
  planIds?: string[];
  retargetPlans: boolean;
  removeSource: boolean;
  /** Encrypted copies may be stored in clear in the new destination (explicit confirmation). */
  allowDecrypt?: boolean;
}

/** The id of the default destination (*Este Mac*), fixed in the backend. */
export const THIS_MAC_DESTINATION = '00000000-0000-7000-8000-000000000001';

/** SSH authentication of a destination, the same shape as a server access (SDD §6.2). */
export type RemoteSshAuthDraft =
  | { method: 'password'; password?: string }
  | { method: 'privateKey'; keyPath: string; passphrase?: string };

/** The SFTP or FTP access of a remote destination, as typed in the wizard. */
export type RemoteAccessDraft =
  | { kind: 'sftp'; port?: number; user: string; auth: RemoteSshAuthDraft }
  | { kind: 'ftp'; port?: number; user: string; password?: string; security?: 'plain' | 'explicitTls' | 'implicitTls' };

/** Where a destination keeps its versions, as typed in the wizard. */
export type DestinationLocationDraft =
  | { type: 'thisMac' }
  | { type: 'volume'; volumeUuid: string; root: string; share?: string }
  /** `hostKey`: the SSH key (or FTPS certificate) the user confirmed after a test (TOFU). */
  | { type: 'remote'; host: string; access: RemoteAccessDraft; root: string; hostKey?: string }
  /** RF-36: a prefix of an S3 bucket; `secretKey` absent keeps the stored one. */
  | {
      type: 's3';
      provider: S3ProviderDto;
      endpoint?: string;
      region: string;
      bucket: string;
      prefix: string;
      pathStyle: boolean;
      accessKey: string;
      secretKey?: string;
    }
  /** a folder of a WebDAV collection; `password` absent keeps the stored one. */
  | { type: 'webDav'; url: string; root: string; user: string; password?: string };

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
  /** `TestDestination` ("Probar"); `measure`: the quick speed measure (SDD §6.11.1). */
  testDestination(target: { destinationId: string } | { draft: DestinationDraft }, measure?: boolean): Promise<DestinationTestDto>;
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
  /** `GetDedupRepository`: the physical and logical space of the deduplicated repository
   *  (`null`: the destination keeps no incremental version, or it cannot be read now). */
  getDedupRepository(destinationId: string): Promise<B.DedupRepositoryDto | null>;
  /** `CompactRepository` ("Compactar ahora", SDD §10.16): runs in the background. */
  compactRepository(destinationId: string): Promise<void>;
  /** `RepairRepository` ("Reparar", SDD §10.8): writes again the chunks of the damaged packs,
   *  copied from the other connected destinations, and verifies the corrupt copies again. */
  repairRepository(destinationId: string): Promise<B.RepairOutcomeDto>;
  /** `RepairVersion` ("Reparar", SDD §10.8): looks again for the bad copies of a version and
   *  writes them again from another destination (in the background). */
  repairVersion(versionId: string): Promise<VersionRepairDto>;
  /** `ExportVersionAsZip` ("Exportar como zip", SDD §16.4): an incremental version as a
   *  plain zip in a folder of this computer. */
  exportVersionAsZip(versionId: string, folder: string): Promise<B.ExportedZipDto>;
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
  // --- Encryption (SDD §16.1) --------------------------------------------------------------
  /** `PrepareDestinationEncryption`: the 24 words of a new recovery sheet. */
  prepareDestinationEncryption(): Promise<RecoveryKeyDto>;
  /** `EnableDestinationEncryption`. */
  enableDestinationEncryption(destinationId: string, password: string, recoveryKey: string, remember: boolean, previousPassword?: string): Promise<void>;
  /** `ChangeDestinationPassword` with the current password or the recovery key. */
  changeDestinationPassword(destinationId: string, current: Credential, newPassword: string, remember: boolean): Promise<void>;
  /** `RotateDestinationKey`: a new key (and recovery sheet). */
  rotateDestinationKey(destinationId: string, password: string, recoveryKey: string): Promise<void>;
  /** `DisableDestinationEncryption`. */
  disableDestinationEncryption(destinationId: string): Promise<void>;
  /** `UnlockDestination`. */
  unlockDestination(destinationId: string, credential: Credential, remember: boolean): Promise<void>;
  /** `LockDestination` ("Bloquear"). */
  lockDestination(destinationId: string): Promise<void>;
  // --- Speed (SDD §6.11.1) -----------------------------------------------------------------
  /** `GetDestinationAdvice`: estimates and recommendation of the wizards. */
  getDestinationAdvice(planId?: string, sizeBytes?: number): Promise<DestinationAdviceDto>;
  // --- Recovery from the copies (SDD §16.2) -----------------------------------------------
  /** `DetectRecoverySources`. */
  detectRecoverySources(): Promise<RecoverySourceDto[]>;
  /** `OpenRecoverySource` → the id of the destination. */
  openRecoverySource(source: RecoverySourceInput, credential: Credential | undefined, remember: boolean): Promise<string>;
  /** `GetRecoverySnapshot`. */
  getRecoverySnapshot(destinationId: string): Promise<RecoverySnapshotDto>;
}
