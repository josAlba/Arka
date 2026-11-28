/**
 * The Git tab (SDD §14.2, §14.10): one table of every Git repository of every server, in the
 * table language of Tareas. The list is `ListGitRepositories` (all servers); the state of each
 * row is the live `GetGitStatus`, asked lazily with at most four in flight (each one connects to
 * a server), with a skeleton while it loads and the error inline. A row opens the Git view.
 */
import { useQueries, useQueryClient } from '@tanstack/react-query';
import { ArrowDown, ArrowUp, ChevronsUpDown, FolderGit2, GitBranch, Plus, ScanSearch, Search } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { Button, Dialog, Field, Menu, Skeleton, TextInput } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { GroupFilterChips } from '@/features/servers/components/groups/GroupFilterChips';
import { UNGROUPED } from '@/lib/contracts';
import { shortId } from '@/lib/contracts-git';
import { errorText } from '@/lib/errors';
import { formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { getBackend, useSchematic } from '@/lib/ipc';
import { gitKeys, useAddGitRepository, useDetectGitRepositories, useGitRepositories } from '@/lib/ipc-git';
import { LoadError } from '@/shell/LoadError';
import { ServerName } from '@/shell/IdentityMark';
import { Screen } from '@/shell/Screen';
import { useToasts } from '@/shell/toasts';
import { openGitRepository } from '../entry';
import { NO_FILTERS, REPO_ACCESSES, filterRows, sortRows, statusWindow, treeState, type GitFilters, type GitRow, type GitSort, type GitSortKey, type RowStatus } from '../model/table';

const GRID = 'grid grid-cols-[minmax(140px,0.9fr)_minmax(200px,1.4fr)_minmax(110px,0.8fr)_minmax(200px,1.4fr)_minmax(130px,0.9fr)_96px_minmax(120px,0.8fr)_96px] items-center gap-x-4';
const COLUMNS: GitSortKey[] = ['server', 'path', 'branch', 'commit', 'tree', 'sync', 'mode', 'detected'];

export default function GitScreen() {
  const { t } = useTranslation('git');
  const { t: tc } = useTranslation();
  const { data: schematic } = useSchematic();
  const repos = useGitRepositories();
  const [filters, setFilters] = useState<GitFilters>(NO_FILTERS);
  const [sort, setSort] = useState<GitSort>({ key: 'server', desc: false });
  const [adding, setAdding] = useState(false);

  const list = useMemo(() => repos.data?.repositories ?? [], [repos.data]);
  // Lazy live state: a stable order, at most four statuses in flight.
  const ordered = useMemo(() => [...list].sort((a, b) => a.serverId.localeCompare(b.serverId) || a.path.localeCompare(b.path)), [list]);
  const queryClient = useQueryClient();
  const settled = ordered.filter((r) => {
    const state = queryClient.getQueryState(gitKeys.status(r.id));
    return state?.status === 'success' || state?.status === 'error';
  }).length;
  const inFlight = statusWindow(settled, ordered.length);
  const gated = useQueries({
    queries: ordered.map((repo, i) => ({
      queryKey: gitKeys.status(repo.id),
      queryFn: () => getBackend().getGitStatus(repo.id),
      enabled: i < inFlight,
      staleTime: 15_000,
      retry: false,
    })),
  });

  const rows: GitRow[] = useMemo(() => {
    const servers = new Map((schematic?.servers ?? []).map((s) => [s.id, s]));
    return ordered.map((repo, i) => {
      const s = servers.get(repo.serverId);
      const q = gated[i];
      const status: RowStatus = q?.data ? { kind: 'ok', status: q.data } : q?.isError ? { kind: 'error', message: errorText(tc, q.error) } : { kind: 'loading' };
      return {
        repo,
        server: { id: repo.serverId, name: s?.name ?? repo.serverId, identity: s?.identity, ...(s?.groupId ? { groupId: s.groupId } : {}) },
        status,
      };
    });
  }, [ordered, gated, schematic, tc]);
  const visible = useMemo(() => sortRows(filterRows(rows, filters, UNGROUPED), sort), [rows, filters, sort]);
  const withChanges = rows.filter((r) => r.status.kind === 'ok' && !treeState(r.status.status).clean).length;
  const eligible = (schematic?.servers ?? []).filter((s) => s.accesses.some((a) => REPO_ACCESSES.includes(a)));

  return (
    <Screen
      title={t('tab.title')}
      summary={
        repos.data && (
          <>
            <span className="text-fg-1">{t('tab.summary', { count: list.length })}</span>
            {withChanges > 0 && <span className="text-warn">{t('tab.withChanges', { count: withChanges })}</span>}
          </>
        )
      }
      actions={
        <>
          <DetectButton servers={eligible} />
          <Button variant="primary" icon={<Plus size={15} aria-hidden />} disabled={eligible.length === 0} onClick={() => setAdding(true)}>
            {t('tab.add')}
          </Button>
        </>
      }
      toolbar={<Toolbar filters={filters} onChange={setFilters} servers={eligible} />}
    >
      {repos.isError && !repos.data ? (
        <LoadError error={repos.error} onRetry={() => void repos.refetch()} />
      ) : !repos.data ? (
        <div className="flex flex-col gap-2">
          {Array.from({ length: 4 }, (_, i) => (
            <Skeleton key={i} className="h-[60px]" />
          ))}
        </div>
      ) : list.length === 0 ? (
        <EmptyGit servers={eligible} onAdd={() => setAdding(true)} />
      ) : visible.length === 0 ? (
        <p className="py-16 text-center text-sm text-fg-3">{t('tab.filtered')}</p>
      ) : (
        <GitTable rows={visible} sort={sort} onSort={(key) => setSort((s) => ({ key, desc: s.key === key ? !s.desc : false }))} />
      )}
      {adding && <AddPathDialog servers={eligible} onClose={() => setAdding(false)} />}
    </Screen>
  );
}

function Toolbar({ filters, onChange, servers }: { filters: GitFilters; onChange: (f: GitFilters) => void; servers: { id: string; name: string }[] }) {
  const { t } = useTranslation('git');
  const set = (patch: Partial<GitFilters>) => onChange({ ...filters, ...patch });
  const server = servers.find((s) => s.id === filters.serverIds[0]);
  const chip = (active: boolean) =>
    cx(
      'flex h-7 shrink-0 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors',
      active ? 'border-info/40 bg-tint-info text-info' : 'border-border-1 text-fg-2 hover:bg-hover hover:text-fg-1',
    );
  return (
    <div className="flex flex-wrap items-center gap-2 pb-4">
      <TextInput
        type="search"
        value={filters.search}
        onChange={(e) => set({ search: e.target.value })}
        placeholder={t('tab.search')}
        aria-label={t('tab.search')}
        leading={<Search size={14} />}
        className="w-72"
      />
      <Menu
        trigger={
          <button type="button" className={chip(server !== undefined)}>
            {t('tab.filters.server')}: {server?.name ?? t('tab.filters.allServers')}
          </button>
        }
        items={[
          { key: 'all', label: t('tab.filters.allServers'), onSelect: () => set({ serverIds: [] }) },
          ...servers.map((s) => ({ key: s.id, label: s.name, onSelect: () => set({ serverIds: [s.id] }) })),
        ]}
      />
      {(['commands', 'readOnly'] as const).map((m) => (
        <button
          key={m}
          type="button"
          aria-pressed={filters.modes.includes(m)}
          onClick={() => set({ modes: filters.modes.includes(m) ? filters.modes.filter((x) => x !== m) : [...filters.modes, m] })}
          className={chip(filters.modes.includes(m))}
        >
          {t(`tab.filters.modes.${m}`)}
        </button>
      ))}
      <button type="button" aria-pressed={filters.changesOnly} onClick={() => set({ changesOnly: !filters.changesOnly })} className={chip(filters.changesOnly)} data-testid="git-filter-changes">
        {t('tab.filters.changes')}
      </button>
      <GroupFilterChips value={filters.groupIds} onChange={(groupIds) => set({ groupIds })} />
    </div>
  );
}

function GitTable({ rows, sort, onSort }: { rows: GitRow[]; sort: GitSort; onSort: (key: GitSortKey) => void }) {
  const { t } = useTranslation('git');
  return (
    <div role="table" aria-label={t('tab.table')} className="rounded-lg border border-border-1 bg-bg-1/60" data-testid="git-table">
      <div role="row" className={cx(GRID, 'h-10 border-b border-border-1 px-5 text-xs text-fg-3')}>
        {COLUMNS.map((c) => {
          const active = sort.key === c;
          const Icon = !active ? ChevronsUpDown : sort.desc ? ArrowDown : ArrowUp;
          return (
            <span key={c} role="columnheader" aria-sort={active ? (sort.desc ? 'descending' : 'ascending') : 'none'}>
              <button
                type="button"
                onClick={() => onSort(c)}
                aria-label={t('tab.sortBy', { column: t(`tab.columns.${c}`) })}
                className={cx('inline-flex items-center gap-1 rounded-sm hover:text-fg-1 focus-visible:outline-2 focus-visible:outline-accent', active && 'text-fg-1')}
              >
                {t(`tab.columns.${c}`)}
                <Icon size={11} aria-hidden className={active ? 'opacity-100' : 'opacity-40'} />
              </button>
            </span>
          );
        })}
      </div>
      <div role="rowgroup">
        {rows.map((row, i) => (
          <GitTableRow key={row.repo.id} row={row} index={i} />
        ))}
      </div>
    </div>
  );
}

function GitTableRow({ row, index }: { row: GitRow; index: number }) {
  const { t } = useTranslation('git');
  const { t: tc } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const { reduced } = useMotionPreference();
  const { repo, server, status } = row;
  const open = () => openGitRepository(repo.id);
  const s = status.kind === 'ok' ? status.status : null;
  const tree = s ? treeState(s) : null;
  const mode =
    repo.mode === 'commands' ? (repo.access === 'local' ? t('tab.modeLocal') : t('tab.modeCommands')) : t('mode.readOnlyVia', { access: tc(`access.${repo.access}`) });
  const loading = <Skeleton className="h-4 w-20" />;
  return (
    <motion.div
      role="row"
      tabIndex={0}
      aria-label={t('tab.open', { path: repo.path, server: server.name })}
      data-testid="git-row"
      data-repo={repo.id}
      onClick={open}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) {
          e.preventDefault();
          open();
        }
      }}
      initial={{ opacity: 0, y: reduced ? 0 : 6 }}
      animate={{ opacity: 1, y: 0 }}
      transition={reduced ? reducedPreset : { ...smooth, delay: Math.min(index, stagger.listMax) * stagger.list }}
      className={cx(
        GRID,
        'relative min-h-[60px] cursor-pointer border-b border-border-1 px-5 py-2.5 text-sm transition-colors last:border-b-0 hover:bg-hover focus-visible:bg-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-accent',
      )}
    >
      <span role="cell" className="min-w-0">
        <ServerName name={server.name} identity={server.identity} size={18} className="inline-flex min-w-0 items-center gap-1.5 text-fg-1" />
      </span>
      <span role="cell" className="flex min-w-0 items-center gap-2">
        <FolderGit2 size={14} aria-hidden className="shrink-0 text-fg-3" />
        <span className="num truncate text-fg-1" title={repo.path}>
          {repo.path}
        </span>
      </span>
      <span role="cell" className="min-w-0">
        {s ? (
          <span className="inline-flex max-w-full items-center gap-1 truncate rounded-full bg-hover px-2 py-0.5 text-xs text-fg-1">
            <GitBranch size={11} aria-hidden />
            <span className="truncate">{s.branch ?? t('header.detached')}</span>
          </span>
        ) : status.kind === 'loading' ? (
          loading
        ) : null}
      </span>
      <span role="cell" className="min-w-0">
        {s ? (
          s.head ? (
            <span className="flex min-w-0 items-baseline gap-2">
              <span className="num shrink-0 text-xs text-fg-3">{shortId(s.head.id)}</span>
              <span className="truncate text-fg-2" title={s.head.summary}>
                {s.head.summary}
              </span>
            </span>
          ) : (
            <span className="text-xs text-fg-3">{t('header.noCommits')}</span>
          )
        ) : status.kind === 'error' ? (
          <span className="line-clamp-2 text-xs text-err" data-testid="git-row-error">
            {t('tab.unreadable', { message: status.message })}
          </span>
        ) : (
          <span className="sr-only">{t('tab.loading')}</span>
        )}
        {status.kind === 'loading' && loading}
      </span>
      <span role="cell" className="min-w-0 text-xs">
        {tree ? (
          tree.clean ? (
            <span className="text-ok">{t('tab.clean')}</span>
          ) : (
            <span className="flex flex-col text-warn">
              {tree.modified > 0 && <span>{t('tab.modified', { count: tree.modified })}</span>}
              {tree.untracked > 0 && <span>{t('tab.untracked', { count: tree.untracked })}</span>}
              {s?.probable && <span className="text-fg-3">{t('tab.probable')}</span>}
            </span>
          )
        ) : status.kind === 'loading' ? (
          loading
        ) : null}
      </span>
      <span role="cell" className="num text-xs text-fg-2">
        {s ? (
          s.upstream ? (
            <span className="flex gap-2">
              <span aria-label={t('tab.ahead', { count: s.ahead })} className={s.ahead > 0 ? 'text-info' : undefined}>
                ↑{s.ahead}
              </span>
              <span aria-label={t('tab.behind', { count: s.behind })} className={s.behind > 0 ? 'text-warn' : undefined}>
                ↓{s.behind}
              </span>
            </span>
          ) : (
            <span className="font-sans text-fg-3">{t('tab.noUpstream')}</span>
          )
        ) : status.kind === 'loading' ? (
          loading
        ) : null}
      </span>
      <span role="cell" className={cx('min-w-0 truncate text-xs', repo.mode === 'readOnly' ? 'text-fg-3' : 'text-fg-2')}>
        {mode}
      </span>
      <span role="cell" className="text-xs text-fg-3">
        {formatRelative(repo.detectedAt, now, locale)}
      </span>
    </motion.div>
  );
}

function DetectButton({ servers }: { servers: { id: string; name: string }[] }) {
  const { t } = useTranslation('git');
  const { t: tc } = useTranslation();
  const detect = useDetectGitRepositories();
  const toast = useToasts((s) => s.push);
  const run = (ids: string[]) =>
    void (async () => {
      let found = 0;
      for (const id of ids) {
        try {
          found += (await detect.mutateAsync(id)).added;
        } catch (e) {
          toast({ tone: 'err', text: errorText(tc, e) });
        }
      }
      toast({ tone: found > 0 ? 'ok' : 'neutral', text: found > 0 ? t('section.detected', { count: found }) : t('section.detectedNone') });
    })();
  return (
    <Menu
      trigger={
        <Button icon={<ScanSearch size={15} aria-hidden />} disabled={servers.length === 0 || detect.isPending}>
          {detect.isPending ? t('section.detecting') : t('tab.detect')}
        </Button>
      }
      items={[
        { key: 'all', label: t('tab.detectAll'), onSelect: () => run(servers.map((s) => s.id)) },
        ...servers.map((s, i) => ({ key: s.id, label: t('tab.detectIn', { name: s.name }), onSelect: () => run([s.id]), separatorBefore: i === 0 })),
      ]}
    />
  );
}

function EmptyGit({ servers, onAdd }: { servers: { id: string; name: string }[]; onAdd: () => void }) {
  const { t } = useTranslation('git');
  return (
    <div className="mx-auto flex max-w-md flex-col items-center py-24 text-center" data-testid="git-empty">
      <span className="grid size-12 place-items-center rounded-lg border border-dashed border-border-2 text-fg-3">
        <FolderGit2 size={20} aria-hidden />
      </span>
      <h2 className="mt-5 text-xl font-semibold tracking-[-0.02em]">{t('tab.empty.title')}</h2>
      <p className="mt-2 text-sm leading-relaxed text-fg-2">{t('tab.empty.body')}</p>
      <div className="mt-6 flex gap-2">
        <DetectButton servers={servers} />
        <Button variant="ghost" icon={<Plus size={15} aria-hidden />} disabled={servers.length === 0} onClick={onAdd}>
          {t('tab.add')}
        </Button>
      </div>
    </div>
  );
}

/** "Añadir ruta…": a server and a path (`AddGitRepository`); opens the Git view when found. */
function AddPathDialog({ servers, onClose }: { servers: { id: string; name: string }[]; onClose: () => void }) {
  const { t } = useTranslation('git');
  const { t: tc } = useTranslation();
  const add = useAddGitRepository();
  const [serverId, setServerId] = useState(servers[0]?.id ?? '');
  const [path, setPath] = useState('/var/www/');
  const error = add.error ? errorText(tc, add.error) : undefined;
  const submit = () =>
    add.mutate(
      { serverId, path },
      {
        onSuccess: (id) => {
          onClose();
          openGitRepository(id);
        },
      },
    );
  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      size="sm"
      icon={<FolderGit2 size={18} />}
      title={t('add.title')}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t('add.cancel')}
          </Button>
          <Button variant="primary" disabled={add.isPending || !serverId || !path.trim().startsWith('/')} onClick={submit}>
            {t('add.submit')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-3">
        <Field label={t('tab.addServer')}>
          {({ id }) => (
            <select
              id={id}
              value={serverId}
              onChange={(e) => setServerId(e.target.value)}
              className="h-9 rounded-sm border border-border-2 bg-bg-0 px-2.5 text-sm text-fg-1 focus-visible:outline-2 focus-visible:outline-accent"
            >
              {servers.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        <Field label={t('add.path')} hint={t('add.hint')} {...(error ? { error } : {})}>
          {({ id, describedBy, invalid }) => (
            <TextInput
              id={id}
              aria-describedby={describedBy}
              aria-invalid={invalid}
              mono
              autoFocus
              value={path}
              onChange={(e) => setPath(e.target.value)}
              onKeyDown={(e) => e.key === 'Enter' && submit()}
            />
          )}
        </Field>
      </div>
    </Dialog>
  );
}
