/**
 * Panel of a server (SDD §14.3): health summary, accesses with their
 * transit locks, tasks, and the sections and actions the features plug in (`slots.tsx`):
 * "Explorar ficheros", "Repositorios", "Abrir terminal", "Restaurar servidor a un momento…".
 */
import { ChevronRight, Lock, LockOpen, PanelsTopLeft, PencilLine, X } from 'lucide-react';
import { navigate } from '@/app/router';
import { motion } from 'motion/react';
import { useMemo, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { reduced as reducedPreset, smooth, stagger } from '@/design-system/motion';
import { IconButton, Tooltip } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AccessConfigDto, ResourceNodeDto, ServerNodeDto, TransitDto } from '@/lib/contracts';
import { formatLatency, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useServer } from '@/lib/ipc';
import { useLiveHealth, withLiveHealth } from '@/lib/server-health';
import { IdentityMark } from '@/shell/IdentityMark';
import { useServerEditor } from '@/features/servers/store';
import { aggregateLineState } from '../../../model/lineStates';
import { hintKey, securityKey, transitAttr, transitKey } from '../../../model/transit';
import { useSchematicUi } from '../../../store';
import { HealthDot } from '../../HealthDot';
import { StateBadge } from '../../StateBadge';
import { StateIcon } from '../../StateIcon';
import { accessEndpoint, accessTransit, sortAccesses } from './accessTransit';
import { ServerPanelSection, type ServerPanelContext } from './slotKit';
import { SERVER_PANEL_ACTIONS, SERVER_PANEL_SECTIONS, bySlotOrder } from './slots';

export function ServerPanel({ node, resources, onClose }: { node: ServerNodeDto; resources: ResourceNodeDto[]; onClose: () => void }) {
  const { t } = useTranslation();
  const detail = useServer(node.id);
  const openEdit = useServerEditor((s) => s.openEdit);
  const ctx: ServerPanelContext = useMemo(
    () => ({ serverId: node.id, node, server: detail.data, resources, close: onClose }),
    [node, detail.data, resources, onClose],
  );
  const sections = useMemo(() => [...SERVER_PANEL_SECTIONS].sort(bySlotOrder), []);
  const actions = useMemo(() => [...SERVER_PANEL_ACTIONS].sort(bySlotOrder), []);

  return (
    <>
      <header className="flex items-start gap-3 border-b border-border-1 px-5 pt-5 pb-4">
        <IdentityMark identity={node.identity} accesses={node.accesses} size={40} state={aggregateLineState(resources.map((r) => r.lineState))} badge />
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-xl font-semibold tracking-[-0.02em]">{node.name}</h2>
          <p className="num truncate text-xs text-fg-3">{node.host}</p>
        </div>
        <IconButton label={t('servers.detail.open', { name: node.name })} icon={<PanelsTopLeft size={15} />} onClick={() => navigate('servers', node.id)} />
        <IconButton label={t('serverPanel.edit', { name: node.name })} icon={<PencilLine size={15} />} onClick={() => openEdit(node.id)} />
        <IconButton label={t('panel.close')} icon={<X size={16} />} onClick={onClose} tooltip={false} />
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
        <StatusSection node={node} resources={resources} lastCheckedAt={detail.data?.lastCheckedAt} />
        <AccessesSection configs={detail.data?.accessConfigs} node={node} />
        <TasksSection resources={resources} />
        {sections.map(({ id, Component }) => (
          <Component key={id} ctx={ctx} />
        ))}
      </div>
      <footer className="flex flex-wrap gap-2 border-t border-border-1 px-5 py-4" aria-label={t('serverPanel.actions')}>
        {actions.map(({ id, Component }) => (
          <Component key={id} ctx={ctx} />
        ))}
      </footer>
    </>
  );
}

export function StatusSection({ node, resources, lastCheckedAt }: { node: ServerNodeDto; resources: ResourceNodeDto[]; lastCheckedAt: string | undefined }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const live = useLiveHealth(node.id);
  const server = withLiveHealth(node, live);
  const aggregate = aggregateLineState(resources.map((r) => r.lineState));
  const failing = resources.filter((r) => r.lineState === 'error').length;
  return (
    <ServerPanelSection title={t('serverPanel.status')} index={0} aside={resources.length > 0 ? <StateBadge state={aggregate} /> : undefined}>
      <dl className="grid grid-cols-2 gap-x-4 gap-y-3">
        <Fact label={t('serverPanel.health')}>
          <span className="flex items-center gap-1.5">
            <HealthDot health={server.health} label={t(`health.${server.health}`)} />
            <span>{t(`health.${server.health}`)}</span>
          </span>
        </Fact>
        <Fact label={t('serverPanel.latency')}>
          <span className="num">{server.latencyMs !== undefined ? formatLatency(server.latencyMs, locale) : '—'}</span>
        </Fact>
        <Fact label={server.health === 'offline' && server.offlineSince ? t('serverPanel.offlineSince') : t('serverPanel.checked')}>
          <span className="num">
            {server.health === 'offline' && server.offlineSince
              ? formatRelative(server.offlineSince, now, locale)
              : lastCheckedAt
                ? formatRelative(lastCheckedAt, now, locale)
                : '—'}
          </span>
        </Fact>
        <Fact label={t('serverPanel.tasks')}>
          <span>{failing > 0 ? t('serverPanel.tasksFailing', { count: resources.length, failing }) : t('serverPanel.taskCount', { count: resources.length })}</span>
        </Fact>
      </dl>
    </ServerPanelSection>
  );
}

export function AccessesSection({
  configs,
  node,
  trailing,
}: {
  configs: AccessConfigDto[] | undefined;
  node: ServerNodeDto;
  /** Extra cells of each access (the detail view: its host-key state and "Probar"). */
  trailing?: (access: AccessConfigDto) => ReactNode;
}) {
  const { t } = useTranslation();
  // Until `GetServer` answers, the kinds of the schematic (without the locks).
  const rows: { kind: AccessConfigDto['kind']; endpoint: string | undefined; transit: TransitDto | undefined; local: boolean; config?: AccessConfigDto }[] = configs
    ? sortAccesses(configs).map((c) => ({ kind: c.kind, endpoint: accessEndpoint(c), transit: accessTransit(c), local: c.kind === 'local' || (c.kind === 'docker' && c.via === 'local'), config: c }))
    : sortAccesses(node.accesses.map((kind) => ({ kind }))).map((a) => ({ kind: a.kind, endpoint: undefined, transit: undefined, local: a.kind === 'local' }));
  return (
    <ServerPanelSection title={t('serverPanel.accesses')} index={1}>
      <ul className="flex flex-col gap-1.5" data-testid="server-panel-accesses">
        {rows.map((row) => (
          <li key={row.kind} className="flex items-center gap-3 rounded-sm bg-hover/60 px-3 py-2 text-sm">
            <span className="w-20 shrink-0 font-medium">{t(`access.${row.kind}`)}</span>
            <span className="num min-w-0 flex-1 truncate text-xs text-fg-3">{row.endpoint ?? (row.local ? t('serverPanel.thisComputer') : '')}</span>
            {row.config?.kind === 'sftp' && row.config.jump && (
              <span className="shrink-0 text-xs text-fg-3">{t('serverPanel.viaBastionHost', { host: row.config.jump.host })}</span>
            )}
            {row.transit ? <AccessLock transit={row.transit} /> : configs && row.local ? <span className="text-xs text-fg-3">{t('serverPanel.noTransit')}</span> : null}
            {trailing && row.config && trailing(row.config)}
          </li>
        ))}
      </ul>
    </ServerPanelSection>
  );
}

function AccessLock({ transit }: { transit: TransitDto }) {
  const { t } = useTranslation();
  const channel = t(transitKey(transit.channel));
  const label = `${t(securityKey(transit))} · ${channel}`;
  const hint = hintKey(transit);
  return (
    <Tooltip content={hint === undefined ? label : `${label}. ${t(hint)}`}>
      <span role="img" tabIndex={0} aria-label={label} data-transit={transitAttr(transit)} className="flex shrink-0 items-center gap-1 text-xs text-fg-2 outline-none focus-visible:ring-2 focus-visible:ring-accent">
        {transit.security === 'verified' ? (
          <Lock size={12} aria-hidden />
        ) : transit.security === 'unverified' ? (
          <Lock size={12} aria-hidden className="text-warn" />
        ) : (
          <LockOpen size={12} aria-hidden className="text-warn" />
        )}
        <span className="hidden sm:inline">{channel}</span>
      </span>
    </Tooltip>
  );
}

export function TasksSection({ resources, onOpen }: { resources: ResourceNodeDto[]; onOpen?: (planId: string) => void }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow();
  const { reduced } = useMotionPreference();
  const select = useSchematicUi((s) => s.select);
  return (
    <ServerPanelSection title={t('serverPanel.tasks')} index={2}>
      {resources.length === 0 ? (
        <p className="text-xs text-fg-3">{t('serverPanel.noTasks')}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {resources.map((r, i) => (
            <motion.li
              key={r.id}
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={reduced ? reducedPreset : { ...smooth, delay: 0.2 + Math.min(i, stagger.listMax) * stagger.list }}
            >
              <button
                type="button"
                onClick={() => (onOpen ? onOpen(r.id) : select({ kind: 'plan', planId: r.id, origin: null }))}
                className="group flex w-full items-center gap-2.5 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-hover focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
                aria-label={t('serverPanel.openTask', { title: r.title, state: t(`lineState.${r.lineState}`) })}
              >
                <StateIcon state={r.lineState} size={13} />
                <span className={r.kind === 'files' ? 'num min-w-0 flex-1 truncate text-sm' : 'min-w-0 flex-1 truncate text-sm'}>{r.title}</span>
                <span className="shrink-0 text-xs text-fg-3">{r.lastRun ? formatRelative(r.lastRun.at, now, locale) : t('serverPanel.neverCopied')}</span>
                <ChevronRight size={13} aria-hidden className="shrink-0 text-fg-3 opacity-0 transition-opacity group-hover:opacity-100" />
              </button>
            </motion.li>
          ))}
        </ul>
      )}
    </ServerPanelSection>
  );
}

function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-xs text-fg-3">{label}</dt>
      <dd className="mt-0.5 truncate text-sm">{children}</dd>
    </div>
  );
}
