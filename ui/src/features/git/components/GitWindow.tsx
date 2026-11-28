/**
 * The Git view of a repository (SDD §14.10): a near full-screen workspace over the app.
 *
 * - Header: path, branch chip, `HEAD` (short id and message), ahead/behind its upstream and
 *   the state of the working tree (expandable list). Read-only mode says so and why.
 * - Toolbar (Commands mode): Fetch, Pull (fast-forward only; merge or rebase chosen
 *   explicitly), Forzar… (checkout forzado of a branch), "Ver ficheros" and "Abrir terminal
 *   aquí". Double-click a branch pill to check it out; reset a commit from its panel.
 * - The graph (virtualised, pages of 200) and the detail of the selected commit.
 */
import * as RadixDialog from '@radix-ui/react-dialog';
import { ArrowDown, ArrowUp, ChevronDown, CloudDownload, FolderOpen, GitBranch, GitPullRequestArrow, Lock, RefreshCw, ShieldAlert, Trash2, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useCallback, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Badge, Button, ConfirmDialog, IconButton, Menu, Skeleton, Tooltip, type MenuItem } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { exploreFiles } from '@/features/files/entry';
import { OpenTerminalButton } from '@/features/terminal/entry';
import type { GitOperationDto, GitOperationResultDto, GitRepositoryDto, GitStatusDto, PullStrategy } from '@/lib/contracts-git';
import { PULL_STRATEGIES, shortId } from '@/lib/contracts-git';
import type { FileAccessKind } from '@/lib/contracts-files';
import { errorText } from '@/lib/errors';
import { useSchematic } from '@/lib/ipc';
import { useGitGraph, useGitRepositories, useGitStatus, useRemoveGitRepository } from '@/lib/ipc-git';
import { useToasts } from '@/shell/toasts';
import { layoutLanes } from '../model/lanes';
import { refsByCommit } from '../model/refs';
import { useGitUi } from '../store';
import { CommitGraph } from './CommitGraph';
import { CommitPanel } from './CommitPanel';
import { OperationDialog } from './OperationDialog';

export function GitWindow() {
  const { reduced } = useMotionPreference();
  const repoId = useGitUi((s) => s.repoId);
  const close = useGitUi((s) => s.close);
  return (
    <RadixDialog.Root open={repoId !== null} onOpenChange={(o) => !o && close()}>
      <AnimatePresence>
        {repoId !== null && (
          <RadixDialog.Portal forceMount>
            <RadixDialog.Overlay asChild forceMount>
              <motion.div className="fixed inset-0 z-40 bg-[var(--scrim)] backdrop-blur-[2px]" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={reduced ? reducedPreset : quick} />
            </RadixDialog.Overlay>
            <RadixDialog.Content
              asChild
              forceMount
              aria-describedby={undefined}
              onOpenAutoFocus={(e) => {
                e.preventDefault();
                (e.currentTarget as HTMLElement | null)?.focus();
              }}
              onEscapeKeyDown={(e) => {
                const el = e.target instanceof Element ? e.target : null;
                if (el?.closest('[role="menu"], input, [role="dialog"] [role="dialog"]')) e.preventDefault();
              }}
            >
              <motion.div
                tabIndex={-1}
                className="fixed inset-3 z-40 flex flex-col overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float outline-none"
                initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.985, y: 12 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.99, y: 6 }}
                transition={reduced ? reducedPreset : spring.soft}
                data-testid="git-window"
              >
                <Workspace key={repoId} repoId={repoId} onClose={close} />
              </motion.div>
            </RadixDialog.Content>
          </RadixDialog.Portal>
        )}
      </AnimatePresence>
    </RadixDialog.Root>
  );
}

const FILE_ACCESSES = new Set<string>(['sftp', 'ftp', 'local']);

function Workspace({ repoId, onClose }: { repoId: string; onClose(): void }) {
  const { t } = useTranslation('git');
  const { t: tt } = useTranslation();
  const repos = useGitRepositories();
  const repo: GitRepositoryDto | undefined = repos.data?.repositories.find((r) => r.id === repoId);
  const schematic = useSchematic();
  const server = schematic.data?.servers.find((s) => s.id === repo?.serverId);
  const status = useGitStatus(repoId);
  const graph = useGitGraph(repoId);
  const selected = useGitUi((s) => s.selected);
  const select = useGitUi((s) => s.select);
  const push = useToasts((s) => s.push);
  const remove = useRemoveGitRepository();
  const [operation, setOperation] = useState<GitOperationDto | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);

  const commits = useMemo(() => graph.data?.pages.flatMap((p) => p.commits) ?? [], [graph.data]);
  const first = graph.data?.pages[0];
  const layout = useMemo(() => layoutLanes(commits), [commits]);
  const refs = useMemo(() => refsByCommit(first?.refs ?? []), [first?.refs]);
  const branches = (first?.refs ?? []).filter((r) => r.kind === 'local');
  const canOperate = repo?.mode === 'commands';
  const loadMore = useCallback(() => void graph.fetchNextPage(), [graph]);
  const refresh = () => {
    void status.refetch();
    void graph.refetch();
  };

  const done = (op: GitOperationDto, result: GitOperationResultDto) => {
    setOperation(null);
    const parts = [t('result.done', { operation: op.kind === 'pull' ? t('actions.pull') : op.kind === 'fetch' ? t('actions.fetch') : t(`dialog.title.${op.kind}`, { target: op.kind === 'resetHard' ? shortId(op.to) : op.branch }) })];
    if (result.from && result.to && result.from !== result.to) parts.push(t('result.moved', { from: shortId(result.from), to: shortId(result.to) }));
    if (result.safety.kind === 'stash' && result.safety.stashed) parts.push(t('result.stashed'));
    if (result.safety.kind === 'backup') parts.push(t('result.backup'));
    push({ tone: 'ok', text: parts.join(' · ') });
  };

  const pullItems: MenuItem[] = PULL_STRATEGIES.filter((s) => s !== 'ffOnly').map((s: PullStrategy) => ({
    key: s,
    label: t('actions.pullWith', { strategy: t(`strategy.${s}`) }),
    onSelect: () => setOperation({ kind: 'pull', strategy: s }),
  }));
  const forceItems: MenuItem[] = branches.map((b) => ({
    key: b.name,
    label: `${t('actions.forceCheckout')} ${b.name}`,
    danger: true,
    onSelect: () => setOperation({ kind: 'forceCheckout', branch: b.name }),
  }));

  return (
    <>
      <header className="flex shrink-0 items-start gap-3 border-b border-border-1 px-5 py-3.5">
        <span className="mt-0.5 grid size-9 shrink-0 place-items-center rounded-md bg-hover text-fg-2">
          <GitBranch size={18} aria-hidden />
        </span>
        <div className="min-w-0 flex-1">
          <RadixDialog.Title className="flex items-center gap-2 text-lg font-semibold tracking-[-0.01em] text-fg-1">
            {t('window.title', { name: repo?.name ?? '…' })}
            {repo?.mode === 'readOnly' && (
              <Tooltip content={t('mode.readOnlyWhy')}>
                <span tabIndex={0} data-testid="git-readonly-badge">
                  <Badge tone="warn" icon={<Lock size={11} aria-hidden />}>
                    {t('mode.readOnlyVia', { access: tt(`access.${repo.access}`) })}
                  </Badge>
                </span>
              </Tooltip>
            )}
          </RadixDialog.Title>
          <p className="num truncate text-xs text-fg-3">
            {server?.name ?? ''} · {repo?.path ?? ''}
          </p>
          <StatusLine status={status.data} loading={status.isPending} error={status.error ? errorText(tt, status.error) : null} onRetry={refresh} />
        </div>
        <IconButton label={t('actions.refresh')} icon={<RefreshCw size={15} />} onClick={refresh} />
        <IconButton label={t('window.remove')} icon={<Trash2 size={15} />} onClick={() => setConfirmRemove(true)} />
        <IconButton label={t('window.close')} icon={<X size={16} />} onClick={onClose} />
      </header>
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-border-1 px-5 py-2">
        {canOperate ? (
          <>
            <Button size="sm" icon={<CloudDownload size={14} />} onClick={() => setOperation({ kind: 'fetch' })}>
              {t('actions.fetch')}
            </Button>
            <span className="inline-flex">
              <Button size="sm" icon={<ArrowDown size={14} />} className="rounded-r-none" onClick={() => setOperation({ kind: 'pull', strategy: 'ffOnly' })}>
                {t('actions.pull')}
              </Button>
              <Menu trigger={<Button size="sm" square className="-ml-px rounded-l-none" icon={<ChevronDown size={13} />} aria-label={t('actions.pull')} />} items={pullItems} align="start" />
            </span>
            {forceItems.length > 0 && (
              <Menu
                trigger={
                  <Button size="sm" variant="danger" icon={<ShieldAlert size={14} />}>
                    {t('actions.force')}
                  </Button>
                }
                items={forceItems}
                align="start"
              />
            )}
          </>
        ) : (
          <span className="flex items-center gap-1.5 text-xs text-fg-3">
            <Lock size={12} aria-hidden /> {t('actions.readOnly')}
          </span>
        )}
        <span className="flex-1" />
        {repo && FILE_ACCESSES.has(repo.access) && (
          <Button
            size="sm"
            variant="ghost"
            icon={<FolderOpen size={14} />}
            onClick={() => {
              onClose();
              exploreFiles(repo.serverId, repo.path, repo.access as FileAccessKind);
            }}
          >
            {t('actions.files')}
          </Button>
        )}
        {repo && <OpenTerminalButton serverId={repo.serverId} cwd={repo.path} {...(server?.name ? { serverName: server.name } : {})} onOpened={onClose} />}
      </div>
      <div className="flex min-h-0 flex-1">
        <section className="flex min-w-0 flex-1 flex-col">
          {graph.isPending ? (
            <div className="flex flex-col gap-2 p-5" aria-label={t('window.loading')}>
              {Array.from({ length: 8 }, (_, i) => (
                <Skeleton key={i} className="h-6" />
              ))}
            </div>
          ) : graph.isError ? (
            <div className="p-5 text-sm">
              <p className="text-err">
                {t('window.error')}: {errorText(tt, graph.error)}
              </p>
              <Button size="sm" className="mt-3" onClick={refresh}>
                {t('window.retry')}
              </Button>
            </div>
          ) : commits.length === 0 ? (
            <p className="p-5 text-sm text-fg-3">{t('graph.empty')}</p>
          ) : (
            <CommitGraph
              commits={commits}
              rows={layout.rows}
              width={layout.width}
              refs={refs}
              head={first?.head}
              headBranch={first?.headBranch}
              selected={selected}
              hasMore={graph.hasNextPage}
              loadingMore={graph.isFetchingNextPage}
              onSelect={select}
              onLoadMore={loadMore}
              {...(canOperate ? { onCheckout: (branch: string) => setOperation({ kind: 'checkout', branch }) } : {})}
            />
          )}
        </section>
        {selected && <CommitPanel repoId={repoId} commit={selected} canOperate={canOperate} onClose={() => select(null)} onSelect={select} onReset={(id) => setOperation({ kind: 'resetHard', to: id })} />}
      </div>
      {operation && <OperationDialog repoId={repoId} operation={operation} onClose={() => setOperation(null)} onDone={(r) => done(operation, r)} />}
      <ConfirmDialog
        open={confirmRemove}
        onOpenChange={setConfirmRemove}
        title={t('window.remove')}
        confirmLabel={t('window.remove')}
        tone="danger"
        pending={remove.isPending}
        onConfirm={() => {
          setConfirmRemove(false);
          remove.mutate(repoId, { onSuccess: onClose });
        }}
      >
        {t('window.removeConfirm', { path: repo?.path ?? '' })}
      </ConfirmDialog>
    </>
  );
}

function StatusLine({ status, loading, error, onRetry }: { status: GitStatusDto | undefined; loading: boolean; error: string | null; onRetry(): void }) {
  const { t } = useTranslation('git');
  const [open, setOpen] = useState(false);
  if (loading) return <Skeleton className="mt-2 h-5 w-80" />;
  if (error || !status)
    return (
      <p className="mt-2 text-xs text-err">
        {t('window.error')}: {error}{' '}
        <button type="button" className="text-info hover:underline" onClick={onRetry}>
          {t('window.retry')}
        </button>
      </p>
    );
  const count = status.changes.length;
  return (
    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 text-xs" data-testid="git-status">
      <span className="inline-flex items-center gap-1 rounded-full bg-accent px-2 py-0.5 font-medium text-accent-fg" data-testid="git-branch">
        <GitBranch size={11} aria-hidden />
        {status.branch ?? t('header.detached')}
      </span>
      {status.head ? (
        <span className="num min-w-0 max-w-[420px] truncate text-fg-2">
          {shortId(status.head.id)} <span className="font-sans">{status.head.summary}</span>
        </span>
      ) : (
        <span className="text-fg-3">{t('header.noCommits')}</span>
      )}
      {status.upstream ? (
        <span className="inline-flex items-center gap-2 text-fg-2" data-testid="git-ahead-behind">
          <span title={t('header.ahead', { count: status.ahead, upstream: status.upstream })} className="inline-flex items-center gap-0.5">
            <ArrowUp size={11} aria-label={t('header.ahead', { count: status.ahead, upstream: status.upstream })} />
            <span className="num">{status.ahead}</span>
          </span>
          <span title={t('header.behind', { count: status.behind, upstream: status.upstream })} className={`inline-flex items-center gap-0.5 ${status.behind > 0 ? 'text-info' : ''}`}>
            <ArrowDown size={11} aria-label={t('header.behind', { count: status.behind, upstream: status.upstream })} />
            <span className="num">{status.behind}</span>
          </span>
          <span className="num text-fg-3">{status.upstream}</span>
        </span>
      ) : (
        <span className="text-fg-3">{t('header.noUpstream')}</span>
      )}
      {count === 0 ? (
        <span className="text-ok">{t('header.clean')}</span>
      ) : (
        <span className="relative">
          <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="inline-flex items-center gap-1 text-warn hover:underline" data-testid="git-changes">
            <GitPullRequestArrow size={11} aria-hidden />
            {t('header.changes', { count })}
            {status.probable && <span className="text-fg-3">· {t('header.probable')}</span>}
            <ChevronDown size={11} aria-hidden />
          </button>
          {open && (
            <ul className="num absolute top-6 left-0 z-20 max-h-60 w-[420px] overflow-auto rounded-md border border-border-2 bg-bg-1 p-2 text-xs shadow-float" aria-label={t('header.showChanges')}>
              {status.changes.map((c) => (
                <li key={`${c.kind}:${c.path}`} className="flex gap-2 py-0.5">
                  <span className="w-28 shrink-0 font-sans text-fg-3">
                    {t(`change.${c.kind}`)}
                    {c.staged ? ` · ${t('change.staged')}` : ''}
                  </span>
                  <span className="truncate text-fg-2">{c.path}</span>
                </li>
              ))}
              {status.changesTruncated && <li className="font-sans text-fg-3">{t('header.truncated')}</li>}
            </ul>
          )}
        </span>
      )}
    </div>
  );
}
