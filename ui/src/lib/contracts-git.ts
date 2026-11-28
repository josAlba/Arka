/**
 * Contract of the Git view (SDD §6.14, §9.2–9.3, §14.10, §15): the repositories Arka knows on
 * each server, what each access can do, the live state of a repository, its commit graph and
 * the operations (Commands mode only). Same shapes as the backend DTOs, with absent optional
 * fields instead of `null`.
 */
import type { AccessKind } from './contracts';

/** `commands`: git runs on the server; `readOnly`: only `.git` is read (FTP, SSH without exec). */
export type GitMode = 'commands' | 'readOnly';

export interface GitRepositoryDto {
  id: string;
  serverId: string;
  access: AccessKind;
  /** Top of the working tree (absolute). */
  path: string;
  /** Last segment of the path. */
  name: string;
  mode: GitMode;
  detectedAt: string;
  /** Added by hand: a detection never forgets it. */
  pinned: boolean;
}

/** `git --version` through exec, stored per access. */
export interface ExecCapabilityDto {
  serverId: string;
  access: AccessKind;
  canExec: boolean;
  gitVersion?: string;
  checkedAt: string;
}

export interface GitRepositoriesDto {
  repositories: GitRepositoryDto[];
  capabilities: ExecCapabilityDto[];
}

export interface GitDetectionDto {
  repositories: GitRepositoryDto[];
  added: number;
  roots: string[];
  mode: GitMode;
  access: AccessKind;
}

export type GitChangeKind = 'modified' | 'added' | 'deleted' | 'renamed' | 'copied' | 'typeChanged' | 'untracked' | 'conflicted';

export interface GitFileChangeDto {
  path: string;
  origPath?: string;
  kind: GitChangeKind;
  staged: boolean;
}

export interface GitCommitDto {
  id: string;
  parents: string[];
  authorName: string;
  authorEmail: string;
  authoredAt: string;
  summary: string;
}

export interface GitStatusDto {
  repoId: string;
  mode: GitMode;
  /** Absent: detached `HEAD`. */
  branch?: string;
  head?: GitCommitDto;
  upstream?: string;
  ahead: number;
  behind: number;
  changes: GitFileChangeDto[];
  changesTruncated: boolean;
  /** Guessed from sizes and dates (read-only mode). */
  probable: boolean;
}

export type GitRefKind = 'local' | 'remote' | 'tag';

export interface GitRefDto {
  name: string;
  kind: GitRefKind;
  target: string;
  upstream?: string;
}

/** A page of the graph, children before parents. */
export interface GitGraphDto {
  commits: GitCommitDto[];
  refs: GitRefDto[];
  head?: string;
  headBranch?: string;
  hasMore: boolean;
  skip: number;
}

export interface GitChangedFileDto {
  path: string;
  oldPath?: string;
  kind: GitChangeKind;
  /** Absent for binary files. */
  additions?: number;
  deletions?: number;
}

export interface GitCommitDetailDto {
  commit: GitCommitDto;
  message: string;
  committerName: string;
  committerEmail: string;
  committedAt: string;
  files: GitChangedFileDto[];
  /** `false` in read-only mode. */
  filesAvailable: boolean;
}

export type PullStrategy = 'ffOnly' | 'merge' | 'rebase';
export const PULL_STRATEGIES: readonly PullStrategy[] = ['ffOnly', 'merge', 'rebase'];

export type GitOperationDto =
  | { kind: 'fetch' }
  | { kind: 'pull'; strategy: PullStrategy }
  | { kind: 'checkout'; branch: string }
  | { kind: 'forceCheckout'; branch: string }
  | { kind: 'resetHard'; to: string };

export interface LostCommitDto {
  id: string;
  summary: string;
}

export interface GitImpactDto {
  modified: string[];
  untracked: string[];
  lostCommits: LostCommitDto[];
  lostCommitsTotal: number;
  target?: string;
  incoming: number;
}

export type SafetyKind = 'none' | 'backup' | 'stash';

export interface SafetyOptionDto {
  kind: SafetyKind;
  planId?: string;
  planName?: string;
}

export interface GitPreviewDto {
  operation: GitOperationDto;
  impact: GitImpactDto;
  destructive: boolean;
  /** What the user must type (destructive operations only). */
  confirmationWord?: string;
  safety: SafetyOptionDto;
  currentBranch?: string;
}

export interface SafetyResultDto {
  kind: SafetyKind;
  runId?: string;
  versionId?: string;
  stashed: boolean;
}

export interface GitOperationResultDto {
  from?: string;
  to?: string;
  output: string;
  safety: SafetyResultDto;
}

/** What the Git view needs from a backend. */
export interface GitBackend {
  /** `ListGitRepositories` (of a server, or of all). No connection. */
  listGitRepositories(serverId?: string): Promise<GitRepositoriesDto>;
  /** `DetectGitRepositories`: walks the server. */
  detectGitRepositories(serverId: string): Promise<GitDetectionDto>;
  /** `AddGitRepository`: a typed path; resolves with the id of its working tree. */
  addGitRepository(serverId: string, path: string, access?: AccessKind): Promise<string>;
  /** `RemoveGitRepository`: Arka forgets it (the files stay). */
  removeGitRepository(repoId: string): Promise<void>;
  /** `ProbeExecCapability`: `git --version` through exec. */
  probeExecCapability(serverId: string, access: AccessKind): Promise<ExecCapabilityDto>;
  getGitStatus(repoId: string): Promise<GitStatusDto>;
  getGitGraph(repoId: string, skip?: number, limit?: number): Promise<GitGraphDto>;
  getGitCommit(repoId: string, commit: string): Promise<GitCommitDetailDto>;
  previewGitOperation(repoId: string, operation: GitOperationDto): Promise<GitPreviewDto>;
  runGitOperation(repoId: string, operation: GitOperationDto, confirmation: string | undefined, safetyBackup: boolean): Promise<GitOperationResultDto>;
}

/** The short form of a commit id. */
export const shortId = (id: string) => id.slice(0, 7);
