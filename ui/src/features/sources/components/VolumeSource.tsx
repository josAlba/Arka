/**
 * Task wizard, Recurso → "Volumen Docker" (RF-58): the volumes of the Docker engine of the
 * server (`ListDockerVolumes`), the containers that use each one, and "pause them during the
 * copy". The copy itself is a files source over the SSH login of the Docker access.
 */
import { Box, HardDrive, PauseCircle } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Skeleton, Switch } from '@/design-system/primitives';
import type { DockerVolumeDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useDockerVolumesQuery } from '@/lib/ipc-containers';
import type { DraftAction } from '@/features/tasks/hooks/useWizardDraft';
import type { WizardDraft } from '@/features/tasks/model/draft';
import { volumeUsers } from '../model/sources';

export function VolumeSource({ serverId, draft, dispatch }: { serverId: string; draft: WizardDraft; dispatch: (a: DraftAction) => void }) {
  const { t } = useTranslation();
  const { t: ts } = useTranslation('sources');
  const volumes = useDockerVolumesQuery(serverId);
  const chosen = draft.dockerVolume;
  const pick = (v: DockerVolumeDto) =>
    dispatch({ type: 'dockerVolume', volume: { name: v.name, pauseContainers: chosen?.pauseContainers ?? false } });
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4" data-testid="volume-source">
      <div className="min-h-0 flex-1 overflow-y-auto rounded-lg border border-border-1 bg-bg-2/60 p-1.5">
        <h3 className="px-2.5 pb-1.5 pt-1 text-sm font-semibold">{ts('volume.pick')}</h3>
        {volumes.isPending && <Skeleton className="m-1 h-14" />}
        {volumes.isError && <p className="p-3 text-sm text-err">{ts('volume.error', { message: errorText(t, volumes.error) })}</p>}
        {volumes.data?.length === 0 && <p className="p-3 text-sm text-fg-3">{ts('volume.empty')}</p>}
        <ul role="radiogroup" aria-label={ts('volume.pick')}>
          {volumes.data?.map((v) => {
            const selected = chosen?.name === v.name;
            return (
              <li key={v.name}>
                <button
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => pick(v)}
                  data-testid={`volume-${v.name}`}
                  className={cx(
                    'flex w-full items-start gap-3 rounded-md px-2.5 py-2 text-left transition-colors duration-150',
                    selected ? 'bg-hover ring-1 ring-accent/50' : 'hover:bg-hover/60',
                  )}
                >
                  <HardDrive size={16} className={cx('mt-0.5 shrink-0', selected ? 'text-ok' : 'text-fg-3')} aria-hidden />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-semibold text-fg-1">{v.name}</span>
                    <span className="num block truncate text-[11px] text-fg-3">{ts('volume.mountpoint', { path: v.mountpoint })}</span>
                    <span className="mt-0.5 flex items-center gap-1 text-[11px] text-fg-2">
                      <Box size={11} aria-hidden />
                      {v.users.length > 0 ? ts('volume.usedBy', { names: volumeUsers(v) }) : ts('volume.unused')}
                    </span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      </div>
      <div className="flex items-start gap-3 rounded-md border border-border-1 bg-bg-2 p-4">
        <PauseCircle size={16} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
        <div className="min-w-0 flex-1">
          <p className="text-sm font-semibold text-fg-1">{ts('volume.pause')}</p>
          <p className="mt-1 max-w-[70ch] text-xs leading-relaxed text-fg-2">{ts('volume.pauseHint')}</p>
          <p className="mt-1 max-w-[70ch] text-xs leading-relaxed text-fg-3">{ts('volume.sshHint')}</p>
        </div>
        <Switch
          checked={chosen?.pauseContainers ?? false}
          disabled={!chosen}
          label={ts('volume.pause')}
          onCheckedChange={(pauseContainers) => chosen && dispatch({ type: 'dockerVolume', volume: { ...chosen, pauseContainers } })}
        />
      </div>
    </div>
  );
}
