/**
 * UI ⇄ backend contract of the server file explorer (SDD §11.6 `RemoteFs`, §14.12): browse
 * over SFTP, FTP/FTPS or local folders, the transfer queue, the text editor with atomic saves
 * and conflicts, deletions with their impact and "Versiones en las copias".
 *
 * Mirrors the generated `bindings.ts` (mapped in `tauri/mappers/files.ts`). Every timestamp
 * is an ISO-8601 string in UTC; every size is in bytes.
 */
import type { TransitDto } from './contracts';
import type { Unsubscribe } from './ipc';

/** The accesses the explorer browses with. */
export type FileAccessKind = 'sftp' | 'ftp' | 'local';
export type FileEntryKind = 'file' | 'directory' | 'symlink';

export interface FileEntryDto {
  name: string;
  /** Absolute path on the server (`/var/www/a.php`; on Windows `/C:/…`). */
  path: string;
  kind: FileEntryKind;
  size: number;
  modifiedAt?: string;
  /** Unix permissions (`0o644`). */
  mode?: number;
  owner?: string;
  group?: string;
  symlinkTarget?: string;
}

/** A quick place of the sidebar. */
export type FilePlaceKind = 'root' | 'home' | 'web' | 'plan' | 'repository' | 'folder';
export interface FilePlaceDto {
  kind: FilePlaceKind;
  label: string;
  path: string;
  /** The task whose root it is (`plan`). */
  planId?: string;
}

/** `GetFileExplorer`: what the explorer can do on a server. */
export interface FileExplorerDto {
  serverId: string;
  serverName: string;
  accesses: { kind: FileAccessKind; transit?: TransitDto }[];
  /** SFTP, then FTP, then local. */
  defaultAccess: FileAccessKind;
  /** Where the explorer opens (a task root, the home folder or `/`). */
  startPath: string;
  places: FilePlaceDto[];
}

/** `ListRemoteDir`: one level, folders first, then by name. */
export interface FileListingDto {
  serverId: string;
  access: FileAccessKind;
  path: string;
  /** Absent at the root. */
  parent?: string;
  entries: FileEntryDto[];
}

export type TextEncoding = 'utf8' | 'latin1';
export type LineEnding = 'lf' | 'crlf';

/** What a save compares against (`Precondition::Unchanged`). */
export interface FileStampDto {
  size: number;
  modifiedAt?: string;
  /** SHA-256 (hex) of the bytes as read. */
  sha256: string;
}

/** `OpenTextFile`: the editor, or why the file cannot be edited. */
export type TextFileDto =
  | {
      kind: 'text';
      path: string;
      name: string;
      /** With `\n` line endings (the original ones are in `lineEnding`). */
      content: string;
      encoding: TextEncoding;
      lineEnding: LineEnding;
      bom: boolean;
      stamp: FileStampDto;
      /** `.env`, `wp-config.php`…: a discreet warning; its content never reaches a log. */
      secretLike: boolean;
    }
  | { kind: 'binary'; path: string; name: string; size: number; secretLike: boolean }
  | { kind: 'tooLarge'; path: string; name: string; size: number; limit: number };

export interface SaveTextFileRequestDto {
  serverId: string;
  access: FileAccessKind;
  path: string;
  content: string;
  encoding: TextEncoding;
  lineEnding: LineEnding;
  bom: boolean;
  /** The stamp read when the file was opened (absent with `force`). */
  expected?: FileStampDto;
  /** Overwrite whatever is on the server now. */
  force: boolean;
}

/** `WriteIgnoreFile`: the `.arkaignore` of a folder (SDD §6.3.2), UTF-8 with `\n`. */
export interface WriteIgnoreFileRequestDto {
  serverId: string;
  access: FileAccessKind;
  /** The folder (absolute). */
  dir: string;
  content: string;
  /** The stamp read when it was opened (absent: a new file, or with `force`). */
  expected?: FileStampDto;
  force?: boolean;
}

/** `SaveTextFile`: saved, or someone changed the file on the server since it was opened. */
export type SaveOutcomeDto = { outcome: 'saved'; stamp: FileStampDto } | { outcome: 'conflict'; current?: FileStampDto };

/** A files task that covers a path, with its latest available version. */
export interface FileCoverDto {
  planId: string;
  planName: string;
  root: string;
  versionId?: string;
  versionAt?: string;
}

/** `PreviewDelete`: what a deletion removes (counts stop at a limit: `truncated`). */
export interface DeletePreviewDto {
  files: number;
  dirs: number;
  bytes: number;
  truncated: boolean;
  covered: FileCoverDto[];
}

export type ConflictChoice = 'overwrite' | 'skip' | 'keepBoth';

/** `PreviewUpload`: the dropped items and which ones already exist in the folder. */
export interface UploadItemDto {
  localPath: string;
  name: string;
  isDir: boolean;
  size: number;
  files: number;
  exists: boolean;
}
export interface UploadPreviewDto {
  remoteDir: string;
  items: UploadItemDto[];
}

export interface EnqueueUploadRequestDto {
  serverId: string;
  access: FileAccessKind;
  remoteDir: string;
  items: { localPath: string; conflict: ConflictChoice }[];
}

export interface EnqueueDownloadRequestDto {
  serverId: string;
  access: FileAccessKind;
  paths: string[];
  /** A folder of this computer (the system dialog). */
  localDir: string;
}

export type TransferKind = 'upload' | 'download' | 'delete';
export type TransferState = 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';

/** A job of the transfer queue (2 at a time per server). */
export interface TransferDto {
  id: string;
  serverId: string;
  serverName: string;
  kind: TransferKind;
  /** File or folder name ("3 elementos" for several). */
  label: string;
  /** Where it reads (local path or server path). */
  from: string;
  /** Where it writes. */
  to: string;
  state: TransferState;
  bytesDone: number;
  bytesTotal?: number;
  itemsDone: number;
  itemsTotal?: number;
  throughputBps: number;
  etaS?: number;
  currentItem?: string;
  /** Error of the last attempt. */
  error?: string;
  /** The error was transient: it is retried automatically (and "Reintentar" is offered). */
  transient: boolean;
  attempts: number;
  createdAt: string;
  finishedAt?: string;
}

/** One version of the backups where a file appears. */
export interface FileVersionDto {
  versionId: string;
  planId: string;
  planName: string;
  createdAt: string;
  size: number;
  sha256?: string;
  modifiedAt?: string;
  /** Differs from the next older version in the list (or it is the oldest). */
  changed: boolean;
}

/** `GetFileVersions`: the versions of the backups where a server file appears. */
export interface FileVersionsDto {
  path: string;
  /** The tasks whose root covers the path. */
  plans: FileCoverDto[];
  /** Newest first. */
  versions: FileVersionDto[];
  /** Versions searched without an index (older ones): unknown. */
  withoutIndex: number;
}

/** The file of the server (or of a version) the actions apply to. */
export interface FileRefDto {
  serverId: string;
  access: FileAccessKind;
  path: string;
}

export interface FilesBackend {
  getFileExplorer(serverId: string): Promise<FileExplorerDto>;
  listRemoteDir(req: FileRefDto): Promise<FileListingDto>;
  createRemoteFolder(req: FileRefDto & { name: string }): Promise<string>;
  renameRemotePath(req: FileRefDto & { newName: string }): Promise<string>;
  previewDelete(req: { serverId: string; access: FileAccessKind; paths: string[] }): Promise<DeletePreviewDto>;
  /** Queues the deletion (a job of the queue). Resolves with its id. */
  deleteRemotePaths(req: { serverId: string; access: FileAccessKind; paths: string[] }): Promise<string>;
  openTextFile(req: FileRefDto): Promise<TextFileDto>;
  saveTextFile(req: SaveTextFileRequestDto): Promise<SaveOutcomeDto>;
  /** Creates or replaces the `.arkaignore` of a folder (SDD §6.3.2). */
  writeIgnoreFile(req: WriteIgnoreFileRequestDto): Promise<SaveOutcomeDto>;
  previewUpload(req: { serverId: string; access: FileAccessKind; remoteDir: string; localPaths: string[] }): Promise<UploadPreviewDto>;
  enqueueUpload(req: EnqueueUploadRequestDto): Promise<string[]>;
  /** "Subir…": the file dialog of the system (empty: cancelled). */
  pickUploadFiles(): Promise<string[]>;
  /** The system dialog to choose a folder of this computer (`null`: cancelled). */
  pickDownloadFolder(): Promise<string | null>;
  /** The system dialog to choose a private key file (`null`: cancelled). */
  pickPrivateKey(): Promise<string | null>;
  enqueueDownload(req: EnqueueDownloadRequestDto): Promise<string[]>;
  listTransfers(): Promise<TransferDto[]>;
  cancelTransfer(transferId: string): Promise<void>;
  retryTransfer(transferId: string): Promise<void>;
  /** Forgets the finished transfers. */
  clearTransfers(): Promise<void>;
  getFileVersions(req: { serverId: string; path: string }): Promise<FileVersionsDto>;
  /** A file inside a version, for the diff against the current one. */
  readVersionFile(req: { versionId: string; path: string }): Promise<TextFileDto>;
  /** `files://transfers`: the whole queue whenever it changes (≤ 5 Hz). */
  onTransfers(listener: (transfers: TransferDto[]) => void): Unsubscribe;
}
