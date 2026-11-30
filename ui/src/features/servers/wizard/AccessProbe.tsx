/**
 * "Probar" in the server wizard: the only place that tests an access (the full test or only the
 * SSH of a database tunnel) and confirms its fingerprint, inside the flow (the TOFU dialog of
 * `AccessTestPanel`).
 *
 * The real backend tests what is saved (`capabilities.testUnsavedAccess`): `prepare` saves the
 * server first and resolves with its id; the mock tests the access as typed. Whatever changes in
 * how an access is tested (the handshake, TLS pinning…) changes here and in `AccessTestPanel`.
 */
import { KeyRound, PlugZap } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Tooltip } from '@/design-system/primitives';
import type { SftpLoginDto } from '@/lib/contracts';
import { toAccessInput, type AccessForm, type HostKeySubject } from '../model/form';
import { AccessTestPanel } from '../components/AccessTestPanel';

export interface AccessProbeProps {
  /** The access as it is saved. */
  access: AccessForm;
  /** The access whose user and password it borrows (SDD §6.2). */
  lender: AccessForm | null;
  host: string;
  serverName: string;
  /** The SFTP login a tunnel borrows (the test of an unsaved access needs it). */
  sftp?: SftpLoginDto;
  /** "Probar SSH": only the SSH tunnel of a database access. */
  tunnelOnly?: boolean;
  /** The SSH of the tunnel is the SFTP access: tested as SFTP ("Probar SSH"). */
  ssh?: boolean;
  /** The server is saved before the test (the button says so). */
  savesFirst: boolean;
  /** Saves if needed; resolves with the server id (`undefined`: not saved, the mock), or `null` to stop. */
  prepare: () => Promise<string | undefined | null>;
  disabled?: boolean;
  onResult?: (ok: boolean) => void;
  onTrusted: (fingerprint: string, subject: HostKeySubject | undefined) => void;
}

export function AccessProbe({ access, lender, host, serverName, sftp, tunnelOnly, ssh, savesFirst, prepare, disabled, onResult, onTrusted }: AccessProbeProps) {
  const { t } = useTranslation();
  const [runKey, setRunKey] = useState(0);
  const [serverId, setServerId] = useState<string | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const sshLike = Boolean(tunnelOnly || ssh);
  const run = async () => {
    setBusy(true);
    const id = await prepare().finally(() => setBusy(false));
    if (id === null) return;
    setServerId(id);
    setRunKey((k) => k + 1);
  };
  const label = savesFirst
    ? t(sshLike ? 'serverWizard.probe.saveAndSsh' : 'serverWizard.probe.saveAndRun')
    : sshLike
      ? t('serverWizard.probe.ssh')
      : runKey > 0
        ? t('serverWizard.probe.again')
        : t('serverWizard.probe.run');
  const button = (
    <Button
      variant={runKey === 0 && !sshLike ? 'primary' : 'secondary'}
      icon={sshLike ? <KeyRound size={14} aria-hidden /> : <PlugZap size={14} aria-hidden />}
      disabled={busy || disabled}
      onClick={() => void run()}
    >
      {label}
    </Button>
  );
  const borrowed = access.loginFrom && lender?.kind === access.loginFrom ? lender : null;
  return (
    <div className="flex flex-col gap-3" data-testid="access-probe">
      <div>{savesFirst ? <Tooltip content={t('serverWizard.probe.saveAndRunHint')}>{button}</Tooltip> : button}</div>
      <AccessTestPanel
        {...(serverId ? { serverId } : {})}
        host={host.trim() || 'localhost'}
        serverName={serverName.trim() || host.trim() || 'localhost'}
        access={toAccessInput(access, borrowed)}
        kindLabel={ssh || tunnelOnly ? t('servers.editor.tunnel.title') : t(`access.${access.kind}`)}
        runKey={runKey}
        {...(tunnelOnly ? { tunnelOnly } : {})}
        {...(sftp ? { sftp } : {})}
        {...(onResult ? { onResult } : {})}
        onTrusted={onTrusted}
      />
    </div>
  );
}
