/** Servidores (SDD §14.4): cards with health, latency, accesses and tasks; register, test, edit, delete. */
import { CircleDashed, CircleX, FileInput, FolderTree, Plus, ServerCog, TriangleAlert, Wifi } from 'lucide-react';
import { AnimatePresence, LayoutGroup } from 'motion/react';
import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Skeleton } from '@/design-system/primitives';
import { UNGROUPED, type ServerDto, type ServerGroupDto } from '@/lib/contracts';
import { useServerGroups, useServers } from '@/lib/ipc';
import { LoadError } from '@/shell/LoadError';
import { Screen } from '@/shell/Screen';
import { DeleteServerDialog } from './components/DeleteServerDialog';
import { ServerCard } from './components/ServerCard';
import { ServerGroupSection } from './components/groups/ServerGroupSection';
import { useGroupActions } from './components/groups/useGroupActions';
import { useServerDrag } from './components/groups/useServerDrag';
import { useGroupDialogs } from './groupDialogs';
import { TestAccessDialog } from './components/TestAccessDialog';
import { countHealth } from './model/health';
import { useServerEditor } from './store';
import { SshImportDialog } from '@/features/daily/components/SshImportDialog';

export default function ServersScreen() {
  const { t } = useTranslation();
  const servers = useServers();
  const openCreate = useServerEditor((s) => s.openCreate);
  const openEdit = useServerEditor((s) => s.openEdit);
  const openAddAccess = useServerEditor((s) => s.openAddAccess);
  const [testing, setTesting] = useState<ServerDto | null>(null);
  const [deleting, setDeleting] = useState<ServerDto | null>(null);
  const groups = useServerGroups();
  const openGroups = useGroupDialogs((s) => s.open);
  const groupActions = useGroupActions();
  const [folded, setFolded] = useState<Record<string, boolean>>({});
  const [importing, setImporting] = useState(false);
  const { t: tDaily } = useTranslation('daily');
  const list = servers.data ?? [];
  const counts = countHealth(list);
  const groupList = [...(groups.data ?? [])].sort((a, b) => a.position - b.position);
  const known = new Set(groupList.map((g) => g.id));
  const draggable = groupList.length > 0;
  /** Drop zone of a server: its group id, or `UNGROUPED` when it has none that exists. */
  const groupKeyOf = (s: ServerDto) => (s.groupId && known.has(s.groupId) ? s.groupId : UNGROUPED);

  const drag = useServerDrag((serverId, key) => {
    const s = list.find((x) => x.id === serverId);
    const group = key === UNGROUPED ? null : groupList.find((g) => g.id === key);
    if (!s || (key !== UNGROUPED && !group) || (s.groupId ?? null) === (group?.id ?? null)) return;
    groupActions.moveServer(s, group?.id ?? null, group?.name ?? t('groups.ungrouped'));
  });

  const card = (s: ServerDto, i: number) => (
    <div
      key={s.id}
      onPointerDown={draggable ? (e) => drag.begin(e, s.id, groupKeyOf(s)) : undefined}
      onClickCapture={drag.consumeClick}
      className={
        draggable
          ? `flex cursor-grab transition-opacity active:cursor-grabbing [&>article]:min-w-0 [&>article]:flex-1 ${drag.draggingId === s.id ? 'opacity-60' : ''}`
          : 'flex [&>article]:min-w-0 [&>article]:flex-1'
      }
    >
      <ServerCard
        server={s}
        index={i}
        groups={groupList}
        onMove={(group) => groupActions.moveServer(s, group?.id ?? null, group?.name ?? t('groups.ungrouped'))}
        onTest={() => setTesting(s)}
        onEdit={() => openEdit(s.id)}
        onAddAccess={() => openAddAccess(s.id)}
        onAppearance={() => openEdit(s.id, { appearance: true })}
        onDelete={() => setDeleting(s)}
      />
    </div>
  );
  const sections: { key: string; group: ServerGroupDto | null; servers: ServerDto[] }[] = [
    ...groupList.map((g) => ({ key: g.id, group: g, servers: list.filter((s) => s.groupId === g.id) })),
    { key: UNGROUPED, group: null, servers: list.filter((s) => !known.has(s.groupId ?? '')) },
  ];

  return (
    <Screen
      title={t('servers.title')}
      summary={
        list.length > 0 && (
          <ul aria-label={t('servers.summary.label')} className="flex flex-wrap items-center gap-x-5 gap-y-1">
            <Count icon={<Wifi size={14} className="text-ok" />} text={t('servers.summary.online', { count: counts.online })} muted={counts.online === 0} />
            <Count icon={<TriangleAlert size={14} className="text-warn" />} text={t('servers.summary.degraded', { count: counts.degraded })} muted={counts.degraded === 0} />
            <Count icon={<CircleX size={14} className="text-err" />} text={t('servers.summary.offline', { count: counts.offline })} muted={counts.offline === 0} />
            <Count icon={<CircleDashed size={14} className="text-fg-3" />} text={t('servers.summary.unknown', { count: counts.unknown })} muted={counts.unknown === 0} />
          </ul>
        )
      }
      actions={
        <>
          <Button icon={<FolderTree size={14} aria-hidden />} onClick={() => openGroups({ kind: 'manage' })}>
            {t('groups.actions.manage')}
          </Button>
          <Button icon={<FileInput size={14} aria-hidden />} onClick={() => setImporting(true)}>
            {tDaily('ssh.button')}
          </Button>
          <Button variant="primary" icon={<Plus size={15} aria-hidden />} onClick={() => openCreate()}>
            {t('servers.new')}
          </Button>
          <SshImportDialog open={importing} onOpenChange={setImporting} />
        </>
      }
    >
      {servers.isError && !servers.data ? (
        <LoadError error={servers.error} onRetry={() => void servers.refetch()} />
      ) : servers.isPending || groups.isPending ? (
        // Both at once: painting the cards before their groups made them fly between sections.
        <div className="grid grid-cols-[repeat(auto-fill,minmax(360px,1fr))] gap-4">
          {Array.from({ length: 6 }, (_, i) => (
            <Skeleton key={i} className="h-[248px] rounded-node" />
          ))}
        </div>
      ) : list.length === 0 ? (
        <div className="mx-auto mt-[12vh] flex max-w-md flex-col items-center text-center">
          <span className="grid size-12 place-items-center rounded-lg bg-tint-ok text-ok">
            <ServerCog size={22} aria-hidden />
          </span>
          <h2 className="mt-5 text-xl font-semibold">{t('servers.empty.title')}</h2>
          <p className="mt-2 text-md leading-relaxed text-fg-2">{t('servers.empty.body')}</p>
          <Button variant="primary" className="mt-6" icon={<Plus size={15} aria-hidden />} onClick={() => openCreate()}>
            {t('servers.empty.cta')}
          </Button>
        </div>
      ) : groupList.length === 0 ? (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(360px,1fr))] gap-4">
          <AnimatePresence initial={true} mode="popLayout">
            {list.map(card)}
          </AnimatePresence>
        </div>
      ) : (
        <LayoutGroup>
          <div className="flex flex-col gap-5">
            {sections.map(({ key, group, servers: members }) => (
              <ServerGroupSection
                key={key}
                group={group}
                groupKey={key}
                over={drag.overKey === key}
                serverCount={members.length}
                taskCount={members.reduce((sum, s) => sum + s.planIds.length, 0)}
                collapsed={folded[key] === true}
                onToggle={() => setFolded((f) => ({ ...f, [key]: !f[key] }))}
              >
                <AnimatePresence initial={true} mode="popLayout">
                  {members.map(card)}
                </AnimatePresence>
              </ServerGroupSection>
            ))}
          </div>
        </LayoutGroup>
      )}
      <TestAccessDialog key={testing?.id ?? 'none'} server={testing} onClose={() => setTesting(null)} />
      <DeleteServerDialog server={deleting} onClose={() => setDeleting(null)} />
    </Screen>
  );
}

function Count({ icon, text, muted }: { icon: ReactNode; text: string; muted: boolean }) {
  return (
    <li className={muted ? 'flex items-center gap-1.5 opacity-50' : 'flex items-center gap-1.5'}>
      <span aria-hidden className="[&_svg]:block">
        {icon}
      </span>
      <span>{text}</span>
    </li>
  );
}
