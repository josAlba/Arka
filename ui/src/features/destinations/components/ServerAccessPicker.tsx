/**
 * «Usar el acceso SFTP de…» (SDD §14.4): fills the location of a remote destination from the
 * SFTP access of a server already configured, so host, port, user, authentication and the
 * confirmed fingerprint are not typed (nor trusted) again. The password and the key
 * passphrase are never read back from the keychain: for a password login they are typed once
 * here. A server reached only through a bastion (`ProxyJump`) is listed but disabled, with
 * the reason: destinations do not support a jump, so copying its host would not connect.
 */
import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { INPUT_CLASS } from '@/design-system/primitives';
import type { AccessConfigDto, ServerDto } from '@/lib/contracts';
import { useServers } from '@/lib/ipc';

type SftpAccess = Extract<AccessConfigDto, { kind: 'sftp' }>;

export function ServerAccessPicker({
  onPick,
  className,
}: {
  onPick: (server: ServerDto, access: SftpAccess) => void;
  className?: string;
}) {
  const { t } = useTranslation('destinations');
  const servers = useServers();
  const [picked, setPicked] = useState<string | null>(null);
  const candidates = useMemo(
    () =>
      (servers.data ?? [])
        .map((server) => ({ server, access: server.accessConfigs.find((a): a is SftpAccess => a.kind === 'sftp') }))
        .filter((c): c is { server: ServerDto; access: SftpAccess } => c.access !== undefined),
    [servers.data],
  );
  if (candidates.length === 0) return null;
  const selected = candidates.find((c) => c.server.id === picked)?.access;
  return (
    <div className={`flex flex-col gap-1.5 ${className ?? ''}`}>
      <label className="text-xs font-medium text-fg-2" htmlFor="destination-server-access">
        {t('wizard.location.useServerAccess')}
      </label>
      <select
        id="destination-server-access"
        className={INPUT_CLASS}
        value={picked ?? ''}
        onChange={(e) => {
          const id = e.target.value;
          setPicked(id || null);
          const candidate = candidates.find((c) => c.server.id === id);
          if (candidate && !candidate.access.jump) onPick(candidate.server, candidate.access);
        }}
      >
        <option value="">{t('wizard.location.useServerAccessNone')}</option>
        {candidates.map((c) => (
          <option key={c.server.id} value={c.server.id} disabled={c.access.jump != null}>
            {c.access.jump
              ? t('wizard.location.serverAccessViaBastion', { name: `${c.server.name} · ${c.access.user}@${c.server.host}` })
              : `${c.server.name} · ${c.access.user}@${c.server.host}`}
          </option>
        ))}
      </select>
      <p className="text-xs leading-relaxed text-fg-3">{t('wizard.location.useServerAccessHint')}</p>
      {selected?.hasSecret && (
        <p role="note" className="text-xs leading-relaxed text-warn" data-testid="password-not-copied">
          {t('wizard.location.serverPasswordNotCopied')}
        </p>
      )}
    </div>
  );
}
