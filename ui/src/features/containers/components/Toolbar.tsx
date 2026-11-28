/**
 * Above the canvas: the grouping (by server / by my groups, remembered), the filter chips
 * (status, server, group), the search, "Solo problemas", "Mostrar tráfico" (off by
 * default: calm by default) and the global pause.
 */
import { Activity, Pause, Play, Plus, Search, TriangleAlert, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, Segmented, TextInput } from '@/design-system/primitives';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import type { ContainerMapDto, ContainerStatus } from '@/lib/contracts-containers';
import { STATUS_META, TONE_TEXT } from '../model/status';
import { useContainersUi, type ContainerView } from '../store';

const STATUSES: readonly ContainerStatus[] = ['failed', 'degraded', 'starting', 'running', 'paused', 'stopped', 'noData'];

function GroupDot({ hue }: { hue: number }) {
  const tones = useIdentityTones(hue);
  return <span className="size-2 rounded-full" style={{ background: tones.base }} aria-hidden />;
}

function Chip({ active, onClick, children, color }: { active: boolean; onClick: () => void; children: React.ReactNode; color?: React.ReactNode }) {
  return (
    <button
      type="button"
      aria-pressed={active}
      onClick={onClick}
      className={cx(
        'inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border px-2.5 text-xs font-medium transition-colors duration-150',
        active ? 'border-accent/60 bg-tint-ok text-fg-1' : 'border-border-1 text-fg-2 hover:border-border-2 hover:text-fg-1',
      )}
    >
      {color}
      {children}
    </button>
  );
}

export function Toolbar({ map, paused, onPause }: { map: ContainerMapDto; paused: boolean; onPause: (paused: boolean) => void }) {
  const { t } = useTranslation('containers');
  const ui = useContainersUi();
  const present = new Set(map.containers.map((c) => c.status));
  const filtering = ui.search || ui.onlyProblems || ui.statuses.length || ui.serverFilter.length || ui.groupFilter.length;
  return (
    <div className="flex flex-col gap-2" data-testid="containers-toolbar">
      <div className="flex items-center gap-3">
        <Segmented<ContainerView>
          label={t('toolbar.view')}
          size="sm"
          value={ui.view}
          onChange={ui.setView}
          options={[
            { value: 'servers', label: t('toolbar.byServer') },
            { value: 'groups', label: t('toolbar.byGroup') },
          ]}
        />
        <div className="relative w-64">
          <TextInput
            aria-label={t('toolbar.search')}
            placeholder={t('toolbar.search')}
            value={ui.search}
            leading={<Search size={13} aria-hidden />}
            onChange={(e) => ui.setSearch(e.target.value)}
          />
        </div>
        <Chip active={ui.onlyProblems} onClick={ui.toggleOnlyProblems}>
          <TriangleAlert size={12} aria-hidden />
          {t('toolbar.onlyProblems')}
        </Chip>
        <Chip active={ui.traffic} onClick={ui.toggleTraffic}>
          <Activity size={12} aria-hidden />
          {t('toolbar.traffic')}
        </Chip>
        <div className="ml-auto flex items-center gap-2">
          {ui.view === 'groups' && (
            <Button size="sm" variant="secondary" icon={<Plus size={13} />} onClick={() => ui.edit('new')}>
              {ui.picked.length > 0 ? t('groups.newWithSelection', { count: ui.picked.length }) : t('toolbar.newGroup')}
            </Button>
          )}
          <Button size="sm" variant="ghost" icon={paused ? <Play size={13} /> : <Pause size={13} />} onClick={() => onPause(!paused)}>
            {paused ? t('toolbar.resume') : t('toolbar.pause')}
          </Button>
        </div>
      </div>
      <div className="flex min-h-7 items-center gap-1.5 overflow-x-auto" role="toolbar" aria-label={t('toolbar.filters')}>
        {STATUSES.filter((s) => present.has(s)).map((s) => {
          const Icon = STATUS_META[s].icon;
          return (
            <Chip key={s} active={ui.statuses.includes(s)} onClick={() => ui.toggleStatus(s)}>
              <Icon size={12} aria-hidden className={TONE_TEXT[STATUS_META[s].tone]} />
              {t(`status.${s}`)}
            </Chip>
          );
        })}
        <span className="mx-1 h-4 w-px bg-border-1" aria-hidden />
        {map.servers.map((s) => (
          <Chip key={s.id} active={ui.serverFilter.includes(s.id)} onClick={() => ui.toggleServer(s.id)}>
            {s.name}
          </Chip>
        ))}
        {ui.view === 'servers' && map.groups.length > 0 && <span className="mx-1 h-4 w-px bg-border-1" aria-hidden />}
        {ui.view === 'servers' &&
          map.groups.map((g) => (
            <Chip key={g.id} active={ui.groupFilter.includes(g.id)} onClick={() => ui.toggleGroup(g.id)} color={<GroupDot hue={g.hue} />}>
              {g.name}
            </Chip>
          ))}
        {filtering ? (
          <Button size="sm" variant="ghost" icon={<X size={12} />} onClick={ui.clearFilters}>
            {t('toolbar.clear')}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
