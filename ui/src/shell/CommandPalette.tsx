/** ⌘K palette (cmdk): run a task now, go to a server, navigate, theme and motion. */
import { guardRunNow } from '@/features/daily/copyGuard';
import * as Dialog from '@radix-ui/react-dialog';
import { Command } from 'cmdk';
import { Accessibility, ArrowRight, ArrowRightLeft, CalendarDays, Telescope, DatabaseBackup, FileDown, FileUp, FolderPlus, FolderSearch, GitBranch, Database, History, ListChecks, ListPlus, Moon, Play, PlayCircle, RotateCcw, Search, Server, ServerCog, ShieldCheck, SquareTerminal, Sun } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset, spring } from '@/design-system/motion';
import { Kbd } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { useTheme } from '@/design-system/useTheme';
import { ROUTES, navigate } from '@/app/router';
import { foldedGroupNodeId, groupNodeId, serverNodeId } from '@/features/schematic/model/graph';
import { GroupDot } from '@/features/servers/components/groups/GroupDot';
import { useGroupActions } from '@/features/servers/components/groups/useGroupActions';
import { useGroupDialogs } from '@/features/servers/groupDialogs';
import { useSchematicUi } from '@/features/schematic/store';
import { useServerEditor } from '@/features/servers/store';
import { useTasksUi } from '@/features/tasks/store';
import { openRestore, restoreServer } from '@/features/restore/entry';
import { exploreVersion } from '@/features/data-explorer/entry';
import { explorerAccess, exploreFiles } from '@/features/files/entry';
import { openTerminal, useTerminalTargets } from '@/features/terminal/entry';
import { openGitRepository } from '@/features/git/entry';
import { useGitRepositories } from '@/lib/ipc-git';
import { latestAvailableVersion } from '@/lib/ipc-explorer';
import { errorText } from '@/lib/errors';
import { useRunPlanNow, useSchematic } from '@/lib/ipc';
import { useStartVerification } from '@/lib/ipc-ops';
import { useOpsDialogs } from '@/features/settings/store/opsDialogs';
import { useDestinationsUi } from '@/features/destinations/store';
import { useDestinations } from '@/lib/ipc-destinations';
import { useCommandPalette } from './commandPaletteStore';
import { useToasts } from './toasts';

export function CommandPalette() {
  const { t } = useTranslation();
  const open = useCommandPalette((s) => s.open);
  const setOpen = useCommandPalette((s) => s.setOpen);
  const { reduced, setting, setSetting } = useMotionPreference();
  const theme = useTheme();
  const { data } = useSchematic();
  const run = useRunPlanNow();
  const requestFocus = useSchematicUi((s) => s.requestFocus);
  const toast = useToasts((s) => s.push);
  const openWizard = useTasksUi((s) => s.openCreate);
  const { t: tDaily } = useTranslation('daily');
  const openServerEditor = useServerEditor((s) => s.openCreate);
  const openGroupDialog = useGroupDialogs((s) => s.open);
  const groupActions = useGroupActions();
  const ops = useOpsDialogs();
  const verify = useStartVerification();
  const verifyAll = () =>
    verify.mutate(undefined, {
      onSuccess: (started) => toast({ tone: started ? 'info' : 'neutral', text: started ? t('ops.verification.started') : t('ops.verification.alreadyRunning') }),
      onError: (e) => toast({ tone: 'err', text: t('ops.verification.failed', { message: errorText(t, e) }) }),
    });
  const groups = [...(data?.groups ?? [])].sort((a, b) => a.position - b.position);
  // "Abrir terminal…" (SDD §14.11): the servers that can open one.
  const terminalTargets = useTerminalTargets();
  const { t: tTerminal } = useTranslation('terminal');
  const { t: tFiles } = useTranslation('files');
  // "Abrir repositorio…" (SDD §14.10): the repositories Arka knows.
  const { t: tGit } = useTranslation('git');
  const { t: tDb } = useTranslation('databases');
  const gitRepos = useGitRepositories().data?.repositories ?? [];
  const fileServers = (data?.servers ?? []).filter((x) => explorerAccess(x.accesses) !== null);
  // "Transferir a otro destino…" (SDD §6.11.2): the destinations holding versions.
  const { t: tDest } = useTranslation('destinations');
  const transferable = (useDestinations().data ?? []).filter((d) => d.versions > 0 && !d.transferId);
  const openTransfer = useDestinationsUi((s) => s.openTransfer);
  const terminalServers = (data?.servers ?? []).filter((s) => terminalTargets.data?.some((x) => x.serverId === s.id && x.kind));
  const goToGroup = (groupId: string) => {
    navigate('schematic');
    const ui = useSchematicUi.getState();
    if (ui.hiddenGroups[groupId]) ui.toggleGroupHidden(groupId);
    // Let the layout settle (the group may just have been shown) before centring it.
    setTimeout(() => requestFocus(ui.collapsedGroups[groupId] ? foldedGroupNodeId(groupId) : groupNodeId(groupId)), 120);
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setOpen(!useCommandPalette.getState().open);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [setOpen]);

  const act = (fn: () => void) => () => {
    setOpen(false);
    fn();
  };

  const runnable = data?.resources.filter((r) => r.enabled && r.lineState !== 'copying') ?? [];
  const serverName = (id: string) => data?.servers.find((s) => s.id === id)?.name ?? '';
  const reducedOn = setting === 'reduced' || (setting === 'system' && reduced);

  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <AnimatePresence>
        {open && (
          <Dialog.Portal forceMount>
            <Dialog.Overlay asChild forceMount>
              <motion.div
                className="fixed inset-0 z-50 bg-[var(--scrim)]"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={reduced ? reducedPreset : quick}
              />
            </Dialog.Overlay>
            <Dialog.Content asChild forceMount aria-describedby={undefined}>
              <motion.div
                className="fixed top-[14vh] left-1/2 z-50 w-[600px] -translate-x-1/2 overflow-hidden rounded-lg border border-border-2 bg-bg-1 shadow-float"
                initial={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97, y: -8 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.98 }}
                transition={reduced ? reducedPreset : spring.snappy}
              >
                <Dialog.Title className="sr-only">{t('palette.title')}</Dialog.Title>
                <Command loop label={t('palette.title')} className="flex flex-col">
                  <div className="flex items-center gap-3 border-b border-border-1 px-4">
                    <Search size={16} className="text-fg-3" aria-hidden />
                    <Command.Input
                      autoFocus
                      placeholder={t('palette.placeholder')}
                      className="h-13 flex-1 bg-transparent text-md text-fg-1 outline-none placeholder:text-fg-3"
                    />
                    <Kbd>esc</Kbd>
                  </div>
                  <Command.List className="max-h-[52vh] overflow-y-auto overscroll-contain p-2">
                    <Command.Empty className="px-3 py-8 text-center text-sm text-fg-3">{t('palette.empty')}</Command.Empty>
                    <Group heading={t('palette.groups.create')}>
                      <Item value="new task nueva tarea" icon={<ListPlus size={15} />} onSelect={act(() => openWizard())}>
                        {t('palette.newTask')}
                      </Item>
                      <Item
                        value="calendar calendario copias horario"
                        icon={<CalendarDays size={15} />}
                        onSelect={act(() => {
                          try {
                            globalThis.localStorage?.setItem('arka.tasks.view', 'calendar');
                          } catch {
                            // storage unavailable: the request below still works
                          }
                          useTasksUi.setState({ requestedView: 'calendar' });
                          navigate('tasks');
                        })}
                      >
                        {tDaily('calendar.palette')}
                      </Item>
                      <Item value="new server nuevo servidor" icon={<ServerCog size={15} />} onSelect={act(() => openServerEditor())}>
                        {t('palette.newServer')}
                      </Item>
                      <Item value="new group nuevo grupo" icon={<FolderPlus size={15} />} onSelect={act(() => openGroupDialog({ kind: 'manage', create: true }))}>
                        {t('groups.palette.create')}
                      </Item>
                    </Group>
                    {groups.length > 0 && (
                      <Group heading={t('groups.palette.heading')}>
                        {groups.map((g) => (
                          <Item key={`go-${g.id}`} value={`group go ${g.name}`} icon={<FolderSearch size={15} />} onSelect={act(() => goToGroup(g.id))}>
                            <GroupDot identity={g.identity} size={16} icon className="mr-2" />
                            {t('groups.palette.goTo', { name: g.name })}
                          </Item>
                        ))}
                        {groups
                          .filter((g) => g.enabledPlanCount > 0)
                          .map((g) => (
                            <Item key={`run-${g.id}`} value={`group run copy ${g.name}`} icon={<PlayCircle size={15} />} onSelect={act(() => groupActions.runAll(g))}>
                              <GroupDot identity={g.identity} size={16} icon className="mr-2" />
                              {t('groups.palette.run', { name: g.name })}
                            </Item>
                          ))}
                      </Group>
                    )}
                    {runnable.length > 0 && (
                      <Group heading={t('palette.groups.run')}>
                        {runnable.map((r) => (
                          <Item
                            key={r.id}
                            value={`run ${r.title} ${serverName(r.serverId)}`}
                            icon={<Play size={15} />}
                            onSelect={act(() => {
                              navigate('schematic');
                              void guardRunNow(r.id, r.title, () =>
                                run.mutate(r.id, {
                                  onSuccess: () => toast({ tone: 'ok', text: t('toast.started', { title: r.title }) }),
                                  onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
                                }),
                              );
                            })}
                          >
                            {t('palette.runPlan', { title: r.title, server: serverName(r.serverId) })}
                          </Item>
                        ))}
                      </Group>
                    )}
                    {(data?.servers.length ?? 0) > 0 && (
                      <Group heading={t('palette.groups.viewServer')}>
                        {data?.servers.map((s) => (
                          <Item key={`view-server-${s.id}`} value={`ver servidor view server detalle ${s.name} ${s.host}`} icon={<Server size={15} />} onSelect={act(() => navigate('servers', s.id))}>
                            {t('palette.viewServer', { name: s.name })}
                            <span className="num ml-2 text-xs text-fg-3">{s.host}</span>
                          </Item>
                        ))}
                      </Group>
                    )}
                    {(data?.resources.length ?? 0) > 0 && (
                      <Group heading={t('palette.groups.tasks')}>
                        {data?.resources.map((r) => (
                          <Item
                            key={`view-${r.id}`}
                            value={`ver tarea view task detalle ${r.title} ${serverName(r.serverId)}`}
                            icon={<ListChecks size={15} />}
                            onSelect={act(() => navigate('tasks', r.id))}
                          >
                            {t('palette.viewTask', { title: r.title, server: serverName(r.serverId) })}
                          </Item>
                        ))}
                      </Group>
                    )}
                    <Group heading={t('palette.groups.navigation')}>
                      <Item value="ir a bases de datos databases go to" icon={<Database size={15} />} onSelect={act(() => navigate('databases'))}>
                        {tDb('palette')}
                      </Item>
                    </Group>
                    <Group heading={t('restore.entry.paletteHeading')}>
                      <Item value="restore restaurar recuperar" icon={<RotateCcw size={15} />} onSelect={act(() => openRestore())}>
                        {t('restore.entry.palette')}
                      </Item>
                      {data?.servers
                        .filter((s) => data.resources.some((r) => r.serverId === s.id))
                        .map((s) => (
                          <Item key={`restore-${s.id}`} value={`restore restaurar ${s.name} ${s.host}`} icon={<History size={15} />} onSelect={act(() => restoreServer(s.id))}>
                            {t('restore.entry.paletteServer', { name: s.name })}
                          </Item>
                        ))}
                    </Group>
                    {terminalServers.length > 0 && (
                      <Group heading={tTerminal('palette.heading')}>
                        {terminalServers.map((s) => (
                          <Item
                            key={`terminal-${s.id}`}
                            value={`terminal terminal shell ssh consola abrir ${s.name} ${s.host}`}
                            icon={<SquareTerminal size={15} />}
                            onSelect={act(() => openTerminal({ serverId: s.id, serverName: s.name }))}
                          >
                            {tTerminal('palette.open', { name: s.name })}
                            <span className="num ml-2 text-xs text-fg-3">{s.host}</span>
                          </Item>
                        ))}
                      </Group>
                    )}
                    {gitRepos.length > 0 && (
                      <Group heading={tGit('palette.heading')}>
                        <Item value="ir a git repositorios go to git" icon={<GitBranch size={15} />} onSelect={act(() => navigate('git'))}>
                          {tGit('tab.palette')}
                        </Item>
                        {gitRepos.map((r) => {
                          const server = data?.servers.find((x) => x.id === r.serverId)?.name ?? '';
                          return (
                            <Item key={`git-${r.id}`} value={`git repositorio rama ${r.name} ${r.path} ${server}`} icon={<GitBranch size={15} />} onSelect={act(() => openGitRepository(r.id))}>
                              {tGit('palette.open', { name: r.name, server })}
                              <span className="num ml-2 text-xs text-fg-3">{r.path}</span>
                            </Item>
                          );
                        })}
                      </Group>
                    )}
                    {transferable.length > 0 && (
                      <Group heading={tDest('screen.title')}>
                        {transferable.map((d) => (
                          <Item
                            key={`transfer-${d.id}`}
                            value={`transfer transferir mover copiar destino disco ${d.name}`}
                            icon={<ArrowRightLeft size={15} />}
                            onSelect={act(() => openTransfer(d.id))}
                          >
                            {tDest('transfer.action', { name: d.name })}
                          </Item>
                        ))}
                      </Group>
                    )}
                    {fileServers.length > 0 && (
                      <Group heading={tFiles('entry.paletteHeading')}>
                        {fileServers.map((x) => (
                          <Item key={`files-${x.id}`} value={`files ficheros explorar sftp ftp ${x.name} ${x.host}`} icon={<FolderSearch size={15} />} onSelect={act(() => exploreFiles(x.id))}>
                            {tFiles('entry.palette', { server: x.name })}
                            <span className="num ml-2 text-xs text-fg-3">{x.host}</span>
                          </Item>
                        ))}
                      </Group>
                    )}
                    <Group heading={t('ops.palette.heading')}>
                      <Item value="export exportar configuracion config xml" icon={<FileUp size={15} />} onSelect={act(() => ops.openExport())}>
                        {t('ops.palette.export')}
                      </Item>
                      <Item value="import importar configuracion config xml" icon={<FileDown size={15} />} onSelect={act(() => ops.openImport())}>
                        {t('ops.palette.import')}
                      </Item>
                      <Item value="verify verificar versiones integridad sha256" icon={<ShieldCheck size={15} />} onSelect={act(verifyAll)}>
                        {t('ops.palette.verifyAll')}
                      </Item>
                      <Item value="rebuild reconstruir registro catalogo" icon={<DatabaseBackup size={15} />} onSelect={act(() => ops.openRebuild())}>
                        {t('ops.palette.rebuild')}
                      </Item>
                    </Group>
                    {(data?.resources ?? []).some((r) => r.kind === 'database') && (
                      <Group heading={t('explorer.entry.paletteHeading')}>
                        {data?.resources
                          .filter((r) => r.kind === 'database')
                          .map((r) => (
                            <Item
                              key={`explore-${r.id}`}
                              value={`explore explorar datos sql ${r.title} ${serverName(r.serverId)}`}
                              icon={<Telescope size={15} />}
                              onSelect={act(() => {
                                latestAvailableVersion(r.id).then(
                                  (versionId) => (versionId ? exploreVersion(versionId) : toast({ tone: 'warn', text: t('explorer.entry.noVersion', { task: r.title }) })),
                                  (e: unknown) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
                                );
                              })}
                            >
                              {t('explorer.entry.palette', { task: r.title })}
                              <span className="num ml-2 text-xs text-fg-3">{`${serverName(r.serverId)} · ${t('explorer.entry.paletteHint')}`}</span>
                            </Item>
                          ))}
                      </Group>
                    )}
                    {data && data.servers.length > 0 && (
                      <Group heading={t('palette.groups.servers')}>
                        {data.servers.map((s) => (
                          <Item
                            key={s.id}
                            value={`server ${s.name} ${s.host}`}
                            icon={<Server size={15} />}
                            onSelect={act(() => {
                              navigate('schematic');
                              requestFocus(serverNodeId(s.id));
                            })}
                          >
                            {t('palette.goServer', { name: s.name })}
                            <span className="num ml-2 text-xs text-fg-3">{s.host}</span>
                          </Item>
                        ))}
                      </Group>
                    )}
                    <Group heading={t('palette.groups.navigation')}>
                      {ROUTES.map((r) => (
                        <Item key={r} value={`go ${t(`nav.${r}`)}`} icon={<ArrowRight size={15} />} onSelect={act(() => navigate(r))}>
                          {t(`nav.${r}`)}
                        </Item>
                      ))}
                    </Group>
                    <Group heading={t('palette.groups.preferences')}>
                      <Item
                        value="theme"
                        icon={theme.theme === 'dark' ? <Sun size={15} /> : <Moon size={15} />}
                        onSelect={act(() => theme.setSetting(theme.theme === 'dark' ? 'light' : 'dark'))}
                      >
                        {theme.theme === 'dark' ? t('palette.themeToLight') : t('palette.themeToDark')}
                      </Item>
                      <Item
                        value="motion reduced"
                        icon={<Accessibility size={15} />}
                        onSelect={act(() => setSetting(reducedOn ? 'full' : 'reduced'))}
                      >
                        {reducedOn ? t('palette.reducedOff') : t('palette.reducedOn')}
                      </Item>
                    </Group>
                  </Command.List>
                </Command>
              </motion.div>
            </Dialog.Content>
          </Dialog.Portal>
        )}
      </AnimatePresence>
    </Dialog.Root>
  );
}

function Group({ heading, children }: { heading: string; children: ReactNode }) {
  return (
    <Command.Group
      heading={heading}
      className="mb-1 [&_[cmdk-group-heading]]:px-3 [&_[cmdk-group-heading]]:pt-2 [&_[cmdk-group-heading]]:pb-1 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:text-fg-3"
    >
      {children}
    </Command.Group>
  );
}

function Item({ value, icon, onSelect, children }: { value: string; icon: ReactNode; onSelect: () => void; children: ReactNode }) {
  return (
    <Command.Item
      value={value}
      onSelect={onSelect}
      className="flex h-10 cursor-default items-center gap-3 rounded-sm px-3 text-sm text-fg-1 data-[selected=true]:bg-hover [&>svg]:text-fg-3"
    >
      {icon}
      <span className="flex min-w-0 flex-1 items-center truncate">{children}</span>
    </Command.Item>
  );
}
