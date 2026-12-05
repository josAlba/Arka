/**
 * Runs `TestAccess` for one access and shows the handshake and its result:
 * version and latency, or the error with a hint. An untrusted SSH host key
 * (or TLS certificate) opens the TOFU dialog automatically. A key never
 * confirmed stops the test before the password is sent (SDD §16): once the
 * user trusts it, the test runs again by itself and logs in.
 */
import { CircleAlert, CircleCheck, KeyRound, ShieldAlert, ShieldCheck } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { Button } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AccessInputDto, AccessTestResultDto, SftpLoginDto } from '@/lib/contracts';
import { resolveTunnel } from '@/lib/tunnel';
import { errorText } from '@/lib/errors';
import { formatLatency } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { useTestAccess, useTrustHostKey } from '@/lib/ipc';
import { useToasts } from '@/shell/toasts';
import { shortFingerprint } from '../model/fingerprint';
import type { HostKeySubject } from '../model/form';
import { HandshakeStrip, type HandshakeState } from './HandshakeStrip';
import { TofuDialog } from './TofuDialog';

export interface AccessTestPanelProps {
  serverId?: string;
  host: string;
  serverName: string;
  access: AccessInputDto;
  kindLabel: string;
  /** Each increment runs the test once (0 = not yet). */
  runKey: number;
  /** The key the user trusted, and what it identifies (the SSH server, a tunnel or a TLS certificate). */
  onTrusted?: (fingerprint: string, subject: HostKeySubject | undefined) => void;
  /** "Probar SSH": only the SSH tunnel of a database access. */
  tunnelOnly?: boolean;
  /** The SFTP login of the form, for a tunnel that borrows it. */
  sftp?: SftpLoginDto;
  /** The outcome of each run (the steps of a database access mark "Guardar y probar"). */
  onResult?: (ok: boolean) => void;
}

export function AccessTestPanel({ serverId, host, serverName, access, kindLabel, runKey, onTrusted, tunnelOnly, sftp, onResult }: AccessTestPanelProps) {
  const { t } = useTranslation();
  const locale = useLocale();
  const { reduced } = useMotionPreference();
  const test = useTestAccess();
  const trust = useTrustHostKey();
  const toast = useToasts((s) => s.push);
  // The result belongs to the run that produced it (a new runKey hides it).
  const [outcome, setOutcome] = useState<{ key: number; result: AccessTestResultDto } | null>(null);
  const result = outcome?.key === runKey ? outcome.result : null;
  const setResult = (update: (r: AccessTestResultDto | null) => AccessTestResultDto | null) =>
    setOutcome((o) => {
      const next = update(o?.result ?? null);
      return next && o ? { key: o.key, result: next } : o;
    });
  const [tofuOpen, setTofuOpen] = useState(false);

  const run = useCallback(() => {
    const key = runKey;
    test.mutate(
      { ...(serverId ? { serverId } : {}), host, access, ...(tunnelOnly ? { tunnelOnly } : {}), ...(sftp ? { sftp } : {}) },
      {
        onSuccess: (r) => {
          setOutcome({ key, result: r });
          // Stopped before logging in: the access is not proven yet.
          onResult?.(r.ok && r.authenticated !== false);
          if (r.ok && r.hostKey && !r.hostKey.trusted) setTofuOpen(true);
        },
        onError: (e) => {
          setOutcome({ key, result: { ok: false, error: { code: 'unknown', message: errorText(t, e) } } });
          onResult?.(false);
        },
      },
    );
    // `test.mutate` is stable; the inputs are read at the moment of the run.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [serverId, host, access, runKey]);

  useEffect(() => {
    if (runKey > 0) run();
    // Only a new runKey triggers a run.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [runKey]);

  if (runKey === 0) return null;

  const state: HandshakeState = test.isPending ? 'testing' : result ? (result.ok ? 'ok' : 'error') : 'idle';
  // The server answered but nothing was sent yet: its key waits for the user.
  const unconfirmed = state === 'ok' && result?.authenticated === false;
  // Whose key it is: the SSH host of a database tunnel (the server itself or a bastion, with
  // its own login or the SFTP one), or the server itself (SSH / FTPS).
  const tunnel = (access.kind === 'mysql' || access.kind === 'postgres' || access.kind === 'mongo') && access.tunnel ? resolveTunnel(access.tunnel, host, sftp) : null;
  const jump = access.kind === 'sftp' && access.jump ? access.jump : null;
  const hostKey = result?.hostKey ?? null;
  const onBastion = hostKey?.subject === 'bastion' && jump !== null;
  const keyHost = tunnel ? tunnel.host : onBastion && jump ? jump.host : host;
  const port = onBastion && jump ? jump.port : tunnel ? tunnel.port : access.kind === 'local' ? 0 : access.kind === 'docker' ? (access.via === 'ssh' ? access.port : 22) : access.port;
  const fingerprintLabel =
    hostKey?.subject === 'bastion'
      ? t('servers.test.fingerprintBastion')
      : hostKey?.subject === 'tunnel'
        ? t('servers.test.fingerprintTunnel')
        : hostKey?.subject === 'certificate'
          ? t('servers.test.fingerprintCertificate')
          : t('servers.test.fingerprint');

  const doTrust = () => {
    if (!hostKey) return;
    trust.mutate(
      { ...(serverId ? { serverId } : {}), host: keyHost, port, fingerprint: hostKey.fingerprint, access: access.kind, jump: hostKey.subject === 'bastion' },
      {
        onSuccess: () => {
          setResult((r) => (r?.hostKey ? { ...r, hostKey: { ...r.hostKey, trusted: true, changed: false } } : r));
          setTofuOpen(false);
          onTrusted?.(hostKey.fingerprint, hostKey.subject);
          toast({ tone: 'ok', text: t('servers.tofu.trusted', { host: keyHost }) });
          // The first test stopped before logging in: now it can.
          if (result?.authenticated === false || hostKey.subject === 'bastion') run();
        },
        onError: (e) => toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) }),
      },
    );
  };

  return (
    <div className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-0/40 px-3.5 py-3">
      <HandshakeStrip state={state} serverName={serverName || host} />
      <div role="status" aria-live="polite" className="min-h-5">
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={state}
            initial={{ opacity: 0, y: reduced ? 0 : 3 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={reduced ? reducedPreset : quick}
          >
            {state === 'testing' && (
              <p className="text-sm text-fg-2" aria-label={t('servers.test.progress', { kind: kindLabel })}>
                {t('servers.test.testing', { kind: kindLabel })}
              </p>
            )}
            {state === 'ok' && result && (
              <div className="flex flex-col gap-2">
                {unconfirmed ? (
                  <div className="flex flex-col gap-1">
                    <p className="flex items-center gap-1.5 text-sm font-medium text-warn">
                      <KeyRound size={14} aria-hidden />
                      {t('servers.test.unconfirmed', { kind: kindLabel })}
                    </p>
                    <p className="text-xs leading-relaxed text-fg-3">{t('servers.test.unconfirmedHint')}</p>
                  </div>
                ) : (
                  <p className="flex items-center gap-1.5 text-sm font-medium text-ok">
                    <CircleCheck size={14} aria-hidden />
                    {t('servers.test.ok', { kind: kindLabel })}
                  </p>
                )}
                <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
                  {result.serverVersion && (
                    <>
                      <dt className="text-fg-3">{t('servers.test.version')}</dt>
                      <dd className="num truncate text-fg-1">{result.serverVersion}</dd>
                    </>
                  )}
                  {result.latencyMs !== undefined && (
                    <>
                      <dt className="text-fg-3">{t('servers.test.latency')}</dt>
                      <dd className="num text-fg-1">{formatLatency(result.latencyMs, locale)}</dd>
                    </>
                  )}
                  {hostKey && (
                    <>
                      <dt className="text-fg-3">{fingerprintLabel}</dt>
                      <dd className="flex flex-wrap items-center gap-2">
                        <span className="num text-fg-1">{shortFingerprint(hostKey.fingerprint)}</span>
                        {hostKey.trusted ? (
                          <span className="inline-flex items-center gap-1 text-ok">
                            <ShieldCheck size={12} aria-hidden />
                            {t('servers.test.trusted')}
                          </span>
                        ) : (
                          <>
                            <span className="inline-flex items-center gap-1 text-warn">
                              <ShieldAlert size={12} aria-hidden />
                              {t('servers.test.pending')}
                            </span>
                            <Button size="sm" variant="ghost" className="h-6 text-info" onClick={() => setTofuOpen(true)}>
                              {t('servers.test.review')}
                            </Button>
                          </>
                        )}
                      </dd>
                    </>
                  )}
                </dl>
              </div>
            )}
            {state === 'error' && result?.error && (
              <div className="flex flex-col gap-1">
                <p className="flex items-center gap-1.5 text-sm font-medium text-err">
                  <CircleAlert size={14} aria-hidden />
                  {t('servers.test.failed', { kind: kindLabel })}
                </p>
                <p className="text-xs leading-relaxed text-fg-1">{result.error.message}</p>
                <p className="text-xs leading-relaxed text-fg-3">{t(`servers.test.hint.${result.error.code}`)}</p>
              </div>
            )}
          </motion.div>
        </AnimatePresence>
      </div>
      <TofuDialog
        open={tofuOpen}
        onOpenChange={setTofuOpen}
        host={keyHost}
        hostKey={hostKey}
        pending={trust.isPending}
        onTrust={doTrust}
        database={access.kind === 'mysql' || access.kind === 'postgres' || access.kind === 'mongo'}
        notSent={result?.authenticated === false}
      />
    </div>
  );
}
