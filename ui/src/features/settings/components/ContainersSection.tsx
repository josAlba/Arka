/**
 * Ajustes → Monitorización de contenedores (SDD §14.4, §10.5): the global pause and the mode
 * of every server with a Docker access (Desactivada / Al mirar / Siempre). With the pause or
 * `Off`, Arka opens no connection to Docker.
 */
import { Container, EyeOff, Eye, Radio, Server } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Segmented, Skeleton, Switch } from '@/design-system/primitives';
import { navigate } from '@/app/router';
import { MONITORING_MODES, type ContainerServerDto, type MonitoringMode } from '@/lib/contracts-containers';
import { errorText } from '@/lib/errors';
import { useContainerMap, useSetContainerMonitoring, useSetContainerMonitoringPaused } from '@/lib/ipc-containers';
import { IdentityMark } from '@/shell/IdentityMark';
import { useToasts } from '@/shell/toasts';
import { Row, Section } from './Section';

const MODE_ICON = { off: EyeOff, onDemand: Eye, always: Radio } as const;

export function ContainersSection() {
  const { t } = useTranslation();
  const map = useContainerMap();
  const pause = useSetContainerMonitoringPaused();
  const toast = useToasts((s) => s.push);
  const paused = map.data?.paused ?? false;
  const servers = map.data?.servers ?? [];

  return (
    <Section id="containers" title={t('settings.containers.title')}>
      <Row
        label={t('settings.containers.pause')}
        hint={paused ? t('settings.containers.paused') : t('settings.containers.pauseHint')}
        control={
          <Switch
            checked={paused}
            disabled={!map.data || pause.isPending}
            label={t('settings.containers.pause')}
            onCheckedChange={(next) =>
              pause.mutate(next, {
                onSuccess: () => toast({ tone: 'info', text: next ? t('settings.containers.pausedToast') : t('settings.containers.resumedToast') }),
                onError: (e) => toast({ tone: 'err', text: t('settings.containers.failed', { message: errorText(t, e) }) }),
              })
            }
          />
        }
      />
      <Row label={t('settings.containers.servers')} hint={t('settings.containers.serversHint')} stacked>
        {!map.data ? (
          <Skeleton className="mt-1 h-24 rounded-sm" />
        ) : servers.length === 0 ? (
          <div className="mt-1 flex items-center gap-3 rounded-sm border border-dashed border-border-2 px-4 py-3">
            <Container size={18} className="shrink-0 text-fg-3" aria-hidden />
            <div className="min-w-0 flex-1">
              <p className="text-sm text-fg-1">{t('settings.containers.empty')}</p>
              <p className="text-xs text-fg-3">{t('settings.containers.emptyHint')}</p>
            </div>
            <Button size="sm" icon={<Server size={13} aria-hidden />} onClick={() => navigate('servers')}>
              {t('settings.containers.goServers')}
            </Button>
          </div>
        ) : (
          <ul className="mt-1 flex flex-col divide-y divide-border-1 rounded-sm border border-border-1" aria-label={t('settings.containers.servers')}>
            {servers.map((s) => (
              <ServerModeRow key={s.id} server={s} paused={paused} />
            ))}
          </ul>
        )}
      </Row>
    </Section>
  );
}

function ServerModeRow({ server: s, paused }: { server: ContainerServerDto; paused: boolean }) {
  const { t } = useTranslation();
  const { t: tc } = useTranslation('containers');
  const setMode = useSetContainerMonitoring();
  const toast = useToasts((x) => x.push);
  const change = (mode: MonitoringMode) =>
    setMode.mutate(
      { serverId: s.id, mode },
      {
        onSuccess: () => toast({ tone: 'neutral', text: t('settings.containers.changed', { name: s.name, mode: tc(`monitoring.${mode}`) }) }),
        onError: (e) => toast({ tone: 'err', text: t('settings.containers.failed', { message: errorText(t, e) }) }),
      },
    );
  return (
    <li className="flex items-center gap-3 px-3 py-2.5" data-testid={`monitoring-row-${s.id}`}>
      <IdentityMark identity={s.identity} size={24} />
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm font-medium text-fg-1">{s.name}</p>
        <p className="num truncate text-xs text-fg-3">
          {s.host} · {t(`settings.containers.via.${s.via}`)}
          {s.engineVersion ? ` · Docker ${s.engineVersion}` : ''}
        </p>
      </div>
      <Segmented
        size="sm"
        label={t('settings.containers.mode', { name: s.name })}
        value={s.monitoring}
        onChange={change}
        className={paused ? 'opacity-60' : undefined}
        options={MONITORING_MODES.map((mode) => {
          const Icon = MODE_ICON[mode];
          return { value: mode, label: tc(`monitoring.${mode}`), icon: <Icon size={12} aria-hidden /> };
        })}
      />
    </li>
  );
}
