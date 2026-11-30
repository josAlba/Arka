/**
 * Detail view of one server (`#/servers/<serverId>`, SDD §14.4), the sibling of the task detail:
 * the same layout, and the same sections as the schematic's server panel (status, accesses with
 * their locks, tasks, space, Git repositories and the actions the features plug in), drawn as
 * cards. It adds what a full view has room for: the health pulse, the host-key state and "Probar"
 * of each access, a summary of its containers, its open alerts and its recent activity.
 */
import { Container, FileUp, PencilLine, PlayCircle, PlugZap, Plus, ShieldAlert, ShieldCheck, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { Badge, Button, Skeleton, Tooltip } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { AlertItem } from '@/features/alerts/components/AlertItem';
import { useContainersUi } from '@/features/containers/store';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import { AccessesSection, StatusSection, TasksSection } from '@/features/schematic/components/panel/server/ServerPanel';
import { ServerSectionChrome } from '@/features/schematic/components/panel/server/chrome';
import type { ServerPanelContext } from '@/features/schematic/components/panel/server/slotKit';
import { SERVER_PANEL_ACTIONS, SERVER_PANEL_SECTIONS, bySlotOrder } from '@/features/schematic/components/panel/server/slots';
import { aggregateLineState } from '@/features/schematic/model/lineStates';
import { useOpsDialogs } from '@/features/settings/store/opsDialogs';
import type { AccessConfigDto, ServerDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { formatDateTime, formatLatency } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useActivity, useRunPlanNow, useSchematic, useServer } from '@/lib/ipc';
import { useAlerts } from '@/lib/ipc-alerts';
import { useContainerMap } from '@/lib/ipc-containers';
import { DetailSection, DetailView, Fact } from '@/shell/DetailView';
import { IdentityMark } from '@/shell/IdentityMark';
import { useToasts } from '@/shell/toasts';
import { shortFingerprint } from '../model/fingerprint';
import { HEALTH_TONE } from '../model/health';
import { useServerEditor } from '../store';
import { DeleteServerDialog } from '../components/DeleteServerDialog';
import { Heartbeat } from '../components/Heartbeat';
import { TestAccessDialog } from '../components/TestAccessDialog';
import { GroupDot } from '../components/groups/GroupDot';

export default function ServerDetail({ serverId }: { serverId: string }) {
  const { t } = useTranslation();
  const schematic = useSchematic();
  const detail = useServer(serverId);
  const node = schematic.data?.servers.find((s) => s.id === serverId);
  const missing = schematic.data !== undefined && !node;
  // Deleted from here ("Eliminar"): back to the list, which no longer has it.
  const seen = useRef(false);
  const present = node !== undefined;
  useEffect(() => {
    if (present) seen.current = true;
    else if (missing && seen.current) navigate('servers', null, { replace: true });
  }, [present, missing]);
  if (!node || !schematic.data) {
    return (
      <DetailView fallback="servers" backLabel={t('servers.title')} title={missing ? t('servers.detail.notFound') : <Skeleton className="h-8 w-64" />} testId="server-detail">
        {missing ? (
          <p className="text-sm text-fg-2 lg:col-span-2">{t('servers.detail.notFoundBody')}</p>
        ) : (
          Array.from({ length: 4 }, (_, i) => <Skeleton key={i} className="h-40" />)
        )}
      </DetailView>
    );
  }
  return <Loaded serverId={serverId} server={detail.data} />;
}

function Loaded({ serverId, server }: { serverId: string; server: ServerDto | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { data } = useSchematic();
  const openEdit = useServerEditor((s) => s.openEdit);
  const openAddAccess = useServerEditor((s) => s.openAddAccess);
  const openEditAccess = useServerEditor((s) => s.openEditAccess);
  const [testing, setTesting] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const node = data?.servers.find((s) => s.id === serverId);
  const resources = useMemo(() => (data?.resources ?? []).filter((r) => r.serverId === serverId), [data, serverId]);
  const group = data?.groups?.find((g) => g.id === node?.groupId);
  const tones = useIdentityTones(node?.identity.hue);
  const ctx: ServerPanelContext | null = useMemo(
    () => (node ? { serverId, node, server, resources, close: () => undefined } : null),
    [serverId, node, server, resources],
  );
  const sections = useMemo(() => [...SERVER_PANEL_SECTIONS].sort(bySlotOrder), []);
  const actions = useMemo(() => [...SERVER_PANEL_ACTIONS].sort(bySlotOrder), []);
  if (!node || !ctx) return null;
  const healthLabel = t(`health.${node.health}`);

  return (
    <ServerSectionChrome.Provider value="card">
      <DetailView
        fallback="servers"
        backLabel={t('servers.title')}
        testId="server-detail"
        leading={<IdentityMark identity={node.identity} accesses={node.accesses} size={48} state={aggregateLineState(resources.map((r) => r.lineState))} badge />}
        title={node.name}
        status={
          <Badge tone={HEALTH_TONE[node.health]}>
            <HealthDot health={node.health} label={healthLabel} />
            {healthLabel}
            {node.latencyMs !== undefined && node.health !== 'offline' && <span className="num"> · {formatLatency(node.latencyMs, locale)}</span>}
          </Badge>
        }
        subtitle={
          <>
            <span className="num text-fg-1">{node.host}</span>
            <span className="inline-flex items-center gap-1.5 text-fg-3">
              <GroupDot identity={group?.identity ?? null} size={14} icon />
              {group?.name ?? t('groups.ungrouped')}
            </span>
          </>
        }
        actions={
          <>
            <Button icon={<PencilLine size={14} aria-hidden />} onClick={() => openEdit(serverId)}>
              {t('servers.card.edit')}
            </Button>
            <Button icon={<Plus size={14} aria-hidden />} disabled={!server} onClick={() => openAddAccess(serverId)}>
              {t('servers.card.addAccess')}
            </Button>
            <Button icon={<PlugZap size={14} aria-hidden />} disabled={!server} onClick={() => setTesting(true)}>
              {t('servers.card.test')}
            </Button>
            <RunAllButton resources={resources} />
            <Button icon={<FileUp size={14} aria-hidden />} onClick={() => useOpsDialogs.getState().openExport({ serverIds: [serverId] })}>
              {t('servers.detail.export')}
            </Button>
            <Button variant="danger" icon={<Trash2 size={14} aria-hidden />} disabled={!server} onClick={() => setDeleting(true)}>
              {t('servers.card.delete')}
            </Button>
          </>
        }
      >
        <DetailSection title={t('servers.detail.pulse')} index={0} testId="server-pulse">
          <Heartbeat
            id={`detail-${serverId}`}
            health={node.health}
            color={node.health === 'offline' ? tones.faint : node.health === 'unknown' ? undefined : tones.base}
            label={t('servers.card.pulse', { name: node.name, health: healthLabel })}
            className="h-12 w-full"
          />
          <div className="mt-4 flex flex-wrap gap-2" aria-label={t('serverPanel.actions')} role="group">
            {actions.map(({ id, Component }) => (
              <Component key={id} ctx={ctx} />
            ))}
          </div>
        </DetailSection>
        <StatusSection node={node} resources={resources} lastCheckedAt={server?.lastCheckedAt} />
        <AccessesSection configs={server?.accessConfigs} node={node} trailing={(a) => <AccessTrust access={a} onTest={() => setTesting(true)} onEdit={() => openEditAccess(serverId, a.kind)} />} />
        <TasksSection resources={resources} onOpen={(planId) => navigate('tasks', planId)} />
        {sections.map(({ id, Component }) => (
          <Component key={id} ctx={ctx} />
        ))}
        {node.accesses.includes('docker') && <ContainersSection serverId={serverId} />}
        <AlertsSection serverId={serverId} />
        <ActivitySection serverId={serverId} />
      </DetailView>
      <TestAccessDialog key={testing ? 'open' : 'closed'} server={testing && server ? server : null} onClose={() => setTesting(false)} />
      <DeleteServerDialog server={deleting && server ? server : null} onClose={() => setDeleting(false)} />
    </ServerSectionChrome.Provider>
  );
}

/** The host key an access trusts (SSH, the tunnel or the FTPS certificate) and its "Probar". */
function AccessTrust({ access: a, onTest, onEdit }: { access: AccessConfigDto; onTest: () => void; onEdit: () => void }) {
  const { t } = useTranslation();
  const pin =
    a.kind === 'sftp' || (a.kind === 'docker' && a.via === 'ssh')
      ? a.hostKey
      : (a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && a.tunnel
        ? (a.tunnel.hostKey ?? null)
        : a.kind === 'ftp' && a.security !== 'plain'
          ? (a.certificate ?? null)
          : undefined;
  return (
    <span className="flex shrink-0 items-center gap-1.5">
      {pin !== undefined && (
        <Tooltip content={pin ? `${t('servers.card.trusted')} · ${shortFingerprint(pin)}` : t('servers.card.untrusted')}>
          <span tabIndex={0} role="img" aria-label={pin ? t('servers.card.trusted') : t('servers.card.untrusted')} className={pin ? 'text-ok' : 'text-warn'}>
            {pin ? <ShieldCheck size={13} aria-hidden /> : <ShieldAlert size={13} aria-hidden />}
          </span>
        </Tooltip>
      )}
      <Button size="sm" variant="ghost" icon={<PlugZap size={12} aria-hidden />} onClick={onTest} aria-label={t('servers.detail.testAccess', { kind: t(`access.${a.kind}`) })}>
        {t('servers.detail.test')}
      </Button>
      <Button size="sm" variant="ghost" icon={<PencilLine size={12} aria-hidden />} onClick={onEdit} aria-label={t('servers.detail.editAccess', { kind: t(`access.${a.kind}`) })}>
        {t('servers.detail.edit')}
      </Button>
    </span>
  );
}

/** "Copiar todo ahora": every enabled task of the server that is not copying already. */
function RunAllButton({ resources }: { resources: { id: string; enabled: boolean; lineState: string }[] }) {
  const { t } = useTranslation();
  const run = useRunPlanNow();
  const toast = useToasts((s) => s.push);
  const runnable = resources.filter((r) => r.enabled && r.lineState !== 'copying');
  return (
    <Button
      icon={<PlayCircle size={14} aria-hidden />}
      disabled={runnable.length === 0}
      onClick={() =>
        void Promise.allSettled(runnable.map((r) => run.mutateAsync(r.id))).then((outcomes) => {
          const failed = outcomes.filter((o) => o.status === 'rejected');
          const first = failed[0];
          if (first && first.status === 'rejected') toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, first.reason) }) });
          else toast({ tone: 'ok', text: t('servers.detail.runAllStarted', { count: outcomes.length }) });
        })
      }
    >
      {t('servers.detail.runAll')}
    </Button>
  );
}

function ContainersSection({ serverId }: { serverId: string }) {
  const { t } = useTranslation();
  const { t: tc } = useTranslation('containers');
  const { data } = useContainerMap();
  const focus = useContainersUi((s) => s.focusServer);
  const entry = data?.servers.find((s) => s.id === serverId);
  const open = () => {
    focus(serverId);
    navigate('containers');
  };
  return (
    <DetailSection
      title={t('servers.detail.containers')}
      index={6}
      testId="server-containers"
      aside={
        <button type="button" onClick={open} className="rounded-sm text-xs font-medium text-info underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-accent">
          {tc('badge.open')}
        </button>
      }
    >
      {!entry ? (
        <p className="text-sm text-fg-3">{t('servers.detail.containersUnknown')}</p>
      ) : (
        <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
          <Fact label={t('servers.detail.containersRunning')}>
            <span className="flex items-center gap-1.5">
              <Container size={13} aria-hidden className="text-fg-3" />
              <span className="num">{tc('badge.label', { running: entry.runningCount, total: entry.containerCount })}</span>
            </span>
          </Fact>
          <Fact label={t('servers.detail.containersProblems')}>
            <span className={entry.problemCount > 0 ? 'text-warn' : 'text-fg-2'}>
              {entry.problemCount > 0 ? tc('badge.problems', { count: entry.problemCount }) : t('servers.detail.none')}
            </span>
          </Fact>
          <Fact label={t('servers.detail.monitoring')}>{t(`servers.docker.modeShort.${entry.monitoring}`)}</Fact>
        </dl>
      )}
    </DetailSection>
  );
}

function AlertsSection({ serverId }: { serverId: string }) {
  const { t } = useTranslation();
  const alerts = useAlerts({ openOnly: true, serverId });
  const items = alerts.data?.pages.flatMap((p) => p.items).slice(0, 5) ?? [];
  return (
    <DetailSection title={t('servers.detail.alerts')} index={7} testId="server-alerts">
      {!alerts.data ? (
        <Skeleton className="h-16" />
      ) : items.length === 0 ? (
        <p className="text-sm text-fg-3">{t('servers.detail.noAlerts')}</p>
      ) : (
        <ul className="-mx-2 flex flex-col">
          {items.map((a) => (
            <li key={a.id}>
              <AlertItem alert={a} compact />
            </li>
          ))}
        </ul>
      )}
    </DetailSection>
  );
}

function ActivitySection({ serverId }: { serverId: string }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const activity = useActivity({ serverIds: [serverId] });
  const items = activity.data?.pages.flatMap((p) => p.items).slice(0, 8) ?? [];
  return (
    <DetailSection title={t('servers.detail.activity')} index={8} testId="server-activity">
      {!activity.data ? (
        <Skeleton className="h-16" />
      ) : items.length === 0 ? (
        <p className="text-sm text-fg-3">{t('servers.detail.noActivity')}</p>
      ) : (
        <ol className="flex flex-col gap-1.5">
          {items.map((a) => (
            <li key={a.id} className="flex min-w-0 items-baseline gap-3 text-sm">
              <span className="num w-32 shrink-0 text-xs text-fg-3">{formatDateTime(a.ts, locale)}</span>
              <span className={a.level === 'error' ? 'min-w-0 text-err' : a.level === 'warn' ? 'min-w-0 text-warn' : 'min-w-0 text-fg-1'}>{a.message}</span>
            </li>
          ))}
        </ol>
      )}
    </DetailSection>
  );
}
