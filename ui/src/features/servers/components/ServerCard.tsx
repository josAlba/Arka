/**
 * A server: its identity (icon or image in its colour), health (dot + ECG heartbeat),
 * latency, host, accesses with their details, tasks (link to Tareas filtered) and last check.
 * The 3 px left edge and the pulse carry its identity colour, as in the schematic's nodes.
 */
import { FileUp, FolderInput, MoreHorizontal, Palette, PencilLine, PlugZap, Plus, ShieldAlert, ShieldCheck, Trash2, Usb } from 'lucide-react';
import { useOpsDialogs } from '@/features/settings/store/opsDialogs';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { navigate } from '@/app/router';
import { opensDetail } from '@/lib/openRow';
import { reduced as reducedPreset, spring, stagger } from '@/design-system/motion';
import { Badge, Button, CountUp, IconButton, Menu, Tooltip } from '@/design-system/primitives';
import { OpenTerminalButton } from '@/features/terminal/entry';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { IdentityMark } from '@/shell/IdentityMark';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { HealthDot } from '@/features/schematic/components/HealthDot';
import { useTasksUi } from '@/features/tasks/store';
import type { AccessConfigDto, ServerDto, ServerGroupDto } from '@/lib/contracts';
import type { DockerAccessConfigDto } from '@/lib/contracts-containers';
import { GroupDot } from './groups/GroupDot';
import { formatClock, formatNumber, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { shortFingerprint } from '../model/fingerprint';
import { HEALTH_TONE } from '../model/health';
import { ACCESS_ICON } from './accessIcons';
import { Heartbeat } from './Heartbeat';

export interface ServerCardProps {
  server: ServerDto;
  index: number;
  onTest: () => void;
  onEdit: () => void;
  /** "Añadir acceso": the wizard at "¿Qué quieres configurar?". */
  onAddAccess?: () => void;
  /** Opens the editor on its appearance. */
  onAppearance?: () => void;
  onDelete: () => void;
  /** Server groups: the menu offers "Mover a …" (keyboard alternative to dragging). */
  groups?: readonly ServerGroupDto[];
  onMove?: (group: ServerGroupDto | null) => void;
}

export function ServerCard({ server: s, index, onTest, onEdit, onAddAccess, onAppearance, onDelete, groups = [], onMove }: ServerCardProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  const now = useNow(15_000);
  const { reduced } = useMotionPreference();
  const setServerFilter = useTasksUi((x) => x.setServerFilter);
  const tone = HEALTH_TONE[s.health];
  const healthLabel = t(`health.${s.health}`);
  const tasks = s.planIds.length;
  const tones = useIdentityTones(s.identity.hue);

  return (
    <motion.article
      layout={!reduced}
      layoutId={reduced ? undefined : `server-card-${s.id}`}
      aria-label={t('servers.card.aria', { name: s.name, host: s.host, health: healthLabel })}
      initial={reduced ? { opacity: 0 } : { opacity: 0, y: 10 }}
      animate={{ opacity: 1, y: 0 }}
      exit={reduced ? { opacity: 0 } : { opacity: 0, scale: 0.97 }}
      transition={reduced ? reducedPreset : { ...spring.soft, delay: Math.min(index, stagger.listMax) * stagger.list }}
      tabIndex={0}
      data-testid="server-card"
      data-server={s.id}
      title={t('servers.detail.open', { name: s.name })}
      // The card opens the server detail; its own controls keep their behaviour (SDD §14.4).
      onClick={(e) => opensDetail(e.currentTarget, e.target) && navigate('servers', s.id)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) {
          e.preventDefault();
          navigate('servers', s.id);
        }
      }}
      className="relative flex cursor-pointer flex-col overflow-hidden rounded-node border border-border-1 bg-bg-2 shadow-node transition-colors hover:border-border-2 focus-visible:outline-2 focus-visible:outline-accent"
    >
      <span
        aria-hidden
        className="absolute inset-y-0 left-0 w-[3px]"
        style={{ background: s.health === 'offline' ? tones.faint : tones.base, opacity: s.health === 'unknown' ? 0.6 : 1, transition: 'background-color 400ms' }}
      />

      <header className="flex items-start gap-3 pt-4 pr-3 pl-5">
        <IdentityMark identity={s.identity} accesses={s.accesses} size={40} state={s.health === 'offline' ? 'offline' : undefined} badge />
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-lg font-semibold tracking-[-0.01em] text-fg-1">{s.name}</h2>
          <p className="num mt-0.5 flex items-center gap-1.5 truncate text-xs text-fg-3">
            <HealthDot health={s.health} label={healthLabel} />
            <span className="truncate">{s.host}</span>
          </p>
        </div>
        <Badge tone={tone} className="mt-0.5 shrink-0">
          {healthLabel}
        </Badge>
        <Menu
          trigger={<IconButton size="sm" label={t('servers.card.actions', { name: s.name })} icon={<MoreHorizontal size={15} />} tooltip={false} />}
          items={[
            { key: 'edit', label: t('servers.card.edit'), icon: <PencilLine size={14} />, onSelect: onEdit },
            ...(onAddAccess ? [{ key: 'addAccess', label: t('servers.card.addAccess'), icon: <Plus size={14} />, onSelect: onAddAccess }] : []),
            ...(onAppearance ? [{ key: 'appearance', label: t('appearance.title'), icon: <Palette size={14} />, onSelect: onAppearance }] : []),
            ...(onMove && groups.length > 0
              ? [
                  ...groups
                    .filter((g) => g.id !== s.groupId)
                    .map((g, i) => ({
                      key: `move-${g.id}`,
                      label: `${t('groups.actions.moveTo')}: ${g.name}`,
                      icon: <GroupDot identity={g.identity} size={14} icon />,
                      onSelect: () => onMove(g),
                      separatorBefore: i === 0,
                    })),
                  ...(s.groupId
                    ? [{ key: 'move-none', label: `${t('groups.actions.moveTo')}: ${t('groups.ungrouped')}`, icon: <FolderInput size={14} />, onSelect: () => onMove(null) }]
                    : []),
                ]
              : []),
            { key: 'export', label: t('ops.menu.exportServer'), icon: <FileUp size={14} />, onSelect: () => useOpsDialogs.getState().openExport({ serverIds: [s.id] }), separatorBefore: true },
            { key: 'delete', label: t('servers.card.delete'), icon: <Trash2 size={14} />, onSelect: onDelete, danger: true, separatorBefore: true },
          ]}
        />
      </header>

      <div className="mt-3 flex items-end gap-4 pr-5 pl-5">
        <Heartbeat
          id={s.id}
          health={s.health}
          color={s.health === 'offline' ? tones.faint : s.health === 'unknown' ? undefined : tones.base}
          label={t('servers.card.pulse', { name: s.name, health: healthLabel })}
          className="h-9 min-w-0 flex-1"
        />
        <div className="shrink-0 text-right">
          {s.health === 'offline' ? (
            <p className="max-w-36 text-xs leading-snug text-err">
              {s.offlineSince ? t('servers.card.offlineSince', { time: formatClock(s.offlineSince, locale) }) : healthLabel}
            </p>
          ) : s.latencyMs !== undefined ? (
            <>
              <p className="num leading-none text-fg-1">
                <CountUp value={s.latencyMs} format={(n) => formatNumber(n, locale)} className="text-2xl font-semibold tracking-[-0.03em]" />
                <span className="ml-1 text-xs text-fg-2">ms</span>
              </p>
              <p className="mt-1 text-[11px] text-fg-3">{t('servers.card.latency')}</p>
            </>
          ) : (
            <p className="text-xs text-fg-3">—</p>
          )}
        </div>
      </div>

      <ul className="mt-4 flex flex-col gap-1.5 px-5">
        {s.accessConfigs.map((a) => (
          <AccessRow key={a.kind} access={a} />
        ))}
        {onAddAccess && (
          <li>
            <button
              type="button"
              onClick={onAddAccess}
              className="inline-flex items-center gap-1.5 rounded-sm py-0.5 text-xs font-medium text-fg-3 transition-colors hover:text-info focus-visible:outline-2 focus-visible:outline-accent"
            >
              <Plus size={12} aria-hidden />
              {t('servers.card.addAccess')}
            </button>
          </li>
        )}
      </ul>

      <footer className="mt-auto flex items-center gap-3 border-t border-border-1 py-2.5 pr-3 pl-5 text-xs">
        {tasks > 0 ? (
          <button
            type="button"
            aria-label={t('servers.card.viewTasks', { name: s.name })}
            onClick={() => {
              setServerFilter(s.id);
              navigate('tasks');
            }}
            className="font-medium text-info hover:underline"
          >
            {t('servers.card.tasks', { count: tasks })}
          </button>
        ) : (
          <span className="text-fg-3">{t('servers.card.noTasks')}</span>
        )}
        <span className="truncate text-fg-3">
          {s.lastCheckedAt ? t('servers.card.checked', { when: formatRelative(s.lastCheckedAt, now, locale) }) : t('servers.card.neverChecked')}
        </span>
        <OpenTerminalButton serverId={s.id} serverName={s.name} variant="icon" className="ml-auto" />
        <Button size="sm" icon={<PlugZap size={13} aria-hidden />} onClick={onTest}>
          {t('servers.card.test')}
        </Button>
      </footer>
    </motion.article>
  );
}

function AccessRow({ access: a }: { access: AccessConfigDto }) {
  const { t } = useTranslation();
  const Icon = ACCESS_ICON[a.kind];
  const detail =
    a.kind === 'mysql' || a.kind === 'postgres'
      ? [t(`servers.card.tls.${a.tls}`), ...(a.tunnel ? [a.tunnel.via === 'server' ? t('servers.card.tunnelSame') : t('servers.card.tunnel', { host: a.tunnel.host })] : [])].join(' · ')
      : a.kind === 'ftp'
        ? t(`servers.card.ftpSecurity.${a.security}`)
        : a.kind === 'sftp'
          ? [a.auth === 'key' ? t('servers.card.keyAuth') : t('servers.card.passwordAuth'), ...(a.jump ? [t('servers.card.viaBastion', { host: a.jump.host })] : [])].join(' · ')
          : '';
  // What a TOFU confirmation protects: the SSH server, the bastion or the FTPS certificate.
  const pin =
    a.kind === 'sftp' || (a.kind === 'docker' && a.via === 'ssh')
      ? { key: a.hostKey, trusted: t('servers.card.trusted'), untrusted: t('servers.card.untrusted') }
      : (a.kind === 'mysql' || a.kind === 'postgres' || a.kind === 'mongo') && a.tunnel
        ? { key: a.tunnel.hostKey, trusted: t('servers.card.trusted'), untrusted: t('servers.card.untrusted') }
        : a.kind === 'ftp' && a.security !== 'plain' && a.certificate
          ? { key: a.certificate, trusted: t('servers.card.certTrusted'), untrusted: t('servers.card.certUntrusted') }
          : null;
  return (
    <li className="flex h-7 items-center gap-2 rounded-sm bg-bg-0/40 px-2 text-xs">
      <Icon size={12} className="shrink-0 text-fg-3" aria-hidden />
      <span className="font-medium text-fg-1">{t(`access.${a.kind}`)}</span>
      {a.kind === 'local' ? (
        a.folder ? (
          <span className="num flex min-w-0 items-center gap-1 truncate text-fg-3" title={a.folder.path} data-testid="server-card-folder">
            {a.folder.volume && <Usb size={11} className="shrink-0" aria-label={a.folder.volume.label} />}
            <span className="truncate">{a.folder.path}</span>
          </span>
        ) : (
          <span className="truncate text-fg-3">{t('servers.card.local')}</span>
        )
      ) : a.kind === 'docker' ? (
        <DockerDetail access={a} />
      ) : (
        <span className="num flex min-w-0 items-center gap-1.5 truncate text-fg-3">
          <span>:{a.port}</span>
          <span aria-hidden>·</span>
          <span className="truncate text-fg-2">{a.user}</span>
          <span aria-hidden>·</span>
          <span className={a.kind === 'ftp' && a.security === 'plain' ? 'font-sans text-warn' : 'font-sans'}>{detail}</span>
        </span>
      )}
      {pin && (
        <Tooltip content={pin.key ? `${pin.trusted} · ${shortFingerprint(pin.key)}` : pin.untrusted}>
          <span
            tabIndex={0}
            role="img"
            aria-label={pin.key ? pin.trusted : pin.untrusted}
            className={pin.key ? 'ml-auto text-ok' : 'ml-auto text-warn'}
          >
            {pin.key ? <ShieldCheck size={13} aria-hidden /> : <ShieldAlert size={13} aria-hidden />}
          </span>
        </Tooltip>
      )}
    </li>
  );
}

/** The Docker access: how it connects (its own login, the SFTP one or this Mac) and the monitoring mode. */
function DockerDetail({ access: a }: { access: DockerAccessConfigDto }) {
  const { t } = useTranslation();
  const mode = t(`servers.docker.modeShort.${a.monitoring}`);
  return (
    <span className="num flex min-w-0 items-center gap-1.5 truncate text-fg-3">
      {a.via === 'ssh' ? (
        <>
          <span>:{a.port}</span>
          <span aria-hidden>·</span>
          <span className="truncate text-fg-2">{a.user}</span>
        </>
      ) : (
        <span className="truncate font-sans">{t(`servers.docker.viaShort.${a.via}`)}</span>
      )}
      <span aria-hidden>·</span>
      <span className="font-sans">{mode}</span>
    </span>
  );
}
