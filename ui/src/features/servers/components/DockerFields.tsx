/**
 * The Docker access of a server (ADR-010): how to reach its engine (the SFTP credentials,
 * an SSH login of its own or the Docker of this Mac), the socket and the monitoring mode.
 * Opening the socket equals `root` on the server: the editor says so.
 */
import { ShieldAlert } from 'lucide-react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Field, Segmented, TextInput } from '@/design-system/primitives';
import { DEFAULT_DOCKER_SOCKET, MONITORING_MODES, type DockerVia } from '@/lib/contracts-containers';
import type { DockerForm } from '../model/form';

const VIAS: readonly DockerVia[] = ['sftp', 'ssh', 'local'];

export interface DockerFieldsProps {
  docker: DockerForm;
  /** The server has an SFTP access (its credentials can be reused). */
  hasSftp: boolean;
  onChange: (patch: Partial<DockerForm>) => void;
  /** The fields of its own SSH login (rendered by the access editor). */
  login: ReactNode;
  sftpError: string | null;
  socketError: string | null;
}

export function DockerFields({ docker, hasSftp, onChange, login, sftpError, socketError }: DockerFieldsProps) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3" data-testid="docker-fields">
      <p role="note" className="flex items-start gap-2 rounded-sm bg-tint-warn px-3 py-2 text-xs leading-relaxed text-fg-2">
        <ShieldAlert size={14} className="mt-px shrink-0 text-warn" aria-hidden />
        <span>{t('servers.docker.rootWarning')}</span>
      </p>
      <div className="flex flex-col items-start gap-1.5">
        <span className="text-xs font-medium text-fg-2">{t('servers.docker.via')}</span>
        <Segmented
          label={t('servers.docker.via')}
          size="sm"
          value={docker.via}
          onChange={(via) => onChange({ via })}
          options={VIAS.map((v) => ({ value: v, label: t(`servers.docker.viaOptions.${v}`) }))}
        />
        <p className="text-xs leading-relaxed text-fg-3">
          {docker.via === 'sftp'
            ? hasSftp
              ? t('servers.docker.sftpHint')
              : t('servers.docker.sftpMissing')
            : t(`servers.docker.viaHint.${docker.via}`)}
        </p>
        {sftpError && <p className="text-xs text-err">{sftpError}</p>}
      </div>
      {docker.via === 'ssh' && login}
      <Field label={t('servers.docker.socket')} hint={t('servers.docker.socketHint')} error={socketError}>
        {({ id, describedBy, invalid }) => (
          <TextInput
            id={id}
            mono
            aria-describedby={describedBy}
            aria-invalid={invalid}
            value={docker.socket}
            placeholder={DEFAULT_DOCKER_SOCKET}
            spellCheck={false}
            onChange={(e) => onChange({ socket: e.target.value })}
          />
        )}
      </Field>
      <div className="flex flex-col items-start gap-1.5">
        <span className="text-xs font-medium text-fg-2">{t('servers.docker.monitoring')}</span>
        <Segmented
          label={t('servers.docker.monitoring')}
          size="sm"
          value={docker.monitoring}
          onChange={(monitoring) => onChange({ monitoring })}
          options={MONITORING_MODES.map((m) => ({ value: m, label: t(`servers.docker.modes.${m}`) }))}
        />
        <p className="text-xs leading-relaxed text-fg-3">{t(`servers.docker.modeHint.${docker.monitoring}`)}</p>
      </div>
    </div>
  );
}
