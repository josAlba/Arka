/**
 * Trust on first use: confirm the SSH host key of a server or a TLS certificate (or a changed
 * one, with a strong warning). `notSent`: the test stopped before the password was sent, and
 * runs again once the key is trusted.
 */
import { KeyRound, ShieldAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog } from '@/design-system/primitives';
import type { HostKeyDto } from '@/lib/contracts';
import { chunkFingerprint } from '../model/fingerprint';
import { Fingerprint } from './Fingerprint';

export function TofuDialog({
  open,
  onOpenChange,
  host,
  hostKey,
  pending,
  onTrust,
  database = false,
  notSent = false,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  host: string;
  hostKey: HostKeyDto | null;
  pending: boolean;
  onTrust: () => void;
  /** The certificate is a database's (not FTPS). */
  database?: boolean;
  notSent?: boolean;
}) {
  const { t } = useTranslation();
  const changed = hostKey?.changed === true;
  const subject = hostKey?.subject ?? 'ssh';
  const title = changed
    ? t('servers.tofu.changedTitle', { host })
    : subject === 'bastion'
      ? t('servers.tofu.bastionTitle', { host })
      : subject === 'tunnel'
        ? t('servers.tofu.tunnelTitle', { host })
        : subject === 'certificate'
          ? t('servers.tofu.certTitle', { host })
          : t('servers.tofu.title', { host });
  const body = changed
    ? t('servers.tofu.changedBody')
    : subject === 'bastion'
      ? t('servers.tofu.bastionBody')
      : subject === 'tunnel'
        ? t('servers.tofu.tunnelBody')
        : subject === 'certificate'
          ? database
            ? t('servers.tofu.dbCertBody')
            : t('servers.tofu.certBody')
          : t('servers.tofu.body');
  const { hash } = chunkFingerprint(hostKey?.fingerprint ?? '');
  return (
    <Dialog
      open={open && hostKey !== null}
      onOpenChange={onOpenChange}
      size="sm"
      icon={changed ? <ShieldAlert size={18} className="text-err" /> : <KeyRound size={18} />}
      title={title}
      description={body}
      footer={
        <>
          <Button variant="ghost" onClick={() => onOpenChange(false)}>
            {t('common.cancel')}
          </Button>
          <Button variant={changed ? 'dangerSolid' : 'primary'} disabled={pending} onClick={onTrust}>
            {changed ? t('servers.tofu.trustChanged') : notSent ? t('servers.tofu.trustAndTest') : t('servers.tofu.trust')}
          </Button>
        </>
      }
    >
      {notSent && !changed && <p className="mb-3 text-xs leading-relaxed text-fg-2">{t('servers.tofu.notSent')}</p>}
      {!changed && (
        <code className="num mb-3 block rounded-sm bg-bg-0/60 px-3 py-2 text-xs whitespace-nowrap text-fg-2 overflow-x-auto">{subject === 'certificate' ? t('servers.tofu.certCommand') : t('servers.tofu.command')}</code>
      )}
      {hostKey && (
        <div
          className="rounded-md border px-4 py-3"
          style={{
            borderColor: changed ? 'color-mix(in oklab, var(--line-err) 45%, transparent)' : 'var(--border-2)',
            background: changed ? 'var(--tint-err)' : 'var(--bg-2)',
          }}
        >
          <dl className="grid grid-cols-[auto_1fr] items-baseline gap-x-4 gap-y-2">
            {hostKey.algorithm && (
              <>
                <dt className="text-xs text-fg-3">{t('servers.tofu.algorithm')}</dt>
                <dd className="num text-sm text-fg-1">{hostKey.algorithm}</dd>
              </>
            )}
            <dt className="text-xs text-fg-3">{t('servers.tofu.fingerprint', { hash: hash || 'SHA256' })}</dt>
            <dd>
              <Fingerprint value={hostKey.fingerprint} />
            </dd>
          </dl>
        </div>
      )}
    </Dialog>
  );
}
