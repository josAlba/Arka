/**
 * Ajustes → Actualizaciones (SDD §16.3): the installed version and what is known of the last
 * one, "Buscar actualizaciones", "Actualizar y reiniciar" with its progress, "Novedades" and
 * "Instalar siempre automáticamente".
 */
import { AlertTriangle, CheckCircle2, CircleArrowUp, Info, LoaderCircle, RefreshCw } from 'lucide-react';
import { motion, useSpring } from 'motion/react';
import { useEffect, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { progressSpring } from '@/design-system/motion';
import { Button, IndeterminateBar, Skeleton, Switch } from '@/design-system/primitives';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { Row, Section } from '@/features/settings/components/Section';
import type { UpdateStatusDto } from '@/lib/contracts-updates';
import { errorText } from '@/lib/errors';
import { formatBytes, formatRelative, formatShortDate } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useCancelUpdate, useCheckForUpdates, useInstallUpdate, useOpenReleaseNotes, useSetAutomaticUpdates, useUpdateStatus } from '@/lib/ipc-updates';
import { downloadFraction, updateActions } from '../model';

export function UpdatesSection() {
  const { t } = useTranslation('updates');
  const { data } = useUpdateStatus();
  return (
    <Section id="updates" title={t('title')}>
      {data ? (
        <Body status={data} />
      ) : (
        <div className="p-5">
          <Skeleton className="h-16" />
        </div>
      )}
    </Section>
  );
}

function Body({ status }: { status: UpdateStatusDto }) {
  const { t } = useTranslation('updates');
  const { t: tt } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const check = useCheckForUpdates();
  const install = useInstallUpdate();
  const cancel = useCancelUpdate();
  const notes = useOpenReleaseNotes();
  const automatic = useSetAutomaticUpdates();
  const can = updateActions(status);
  const checking = status.phase === 'checking';
  const failed = [check, install, cancel, notes, automatic].find((m) => m.isError)?.error;

  return (
    <>
      <Row
        label={<span className="tnum">{t('installed', { version: status.currentVersion })}</span>}
        hint={
          <span role="status" className="flex items-start gap-1.5" data-testid="update-status">
            <PhaseIcon status={status} />
            <span className="tnum">
              {statusText(t, status, locale)}
              {status.lastCheckedAt && (status.phase === 'upToDate' || status.phase === 'available') && ` ${t('lastChecked', { when: formatRelative(status.lastCheckedAt, now, locale) })}.`}
            </span>
          </span>
        }
        control={
          <div className="flex items-center gap-2">
            {status.available && (
              <Button variant="ghost" onClick={() => notes.mutate()}>
                {t('actions.notes')}
              </Button>
            )}
            {can.check && (
              <Button icon={<RefreshCw size={14} className={checking ? 'loop-spin' : undefined} aria-hidden />} disabled={checking} onClick={() => check.mutate()}>
                {t('actions.check')}
              </Button>
            )}
            {can.install && (
              <Button variant="primary" icon={<CircleArrowUp size={14} aria-hidden />} disabled={install.isPending} onClick={() => install.mutate()}>
                {t('actions.install')}
              </Button>
            )}
            {can.cancel && <Button onClick={() => cancel.mutate()}>{t('actions.cancel')}</Button>}
          </div>
        }
      >
        {status.phase === 'downloading' && (
          <div className="mt-3">
            <DownloadBar fraction={downloadFraction(status)} label={t('progress')} />
          </div>
        )}
        {status.error && (
          <Warning testId="update-error" title={status.error.details}>
            {t(`error.${status.error.kind}`, { version: status.currentVersion })}
          </Warning>
        )}
        {failed ? <Warning testId="update-failed">{t('actions.failed', { message: errorText(tt, failed) })}</Warning> : null}
      </Row>
      <Row
        label={t('automatic')}
        hint={status.support === 'asksPassword' ? t('automaticPassword') : t('automaticHint')}
        control={
          <Switch
            checked={status.automatic && status.support !== 'asksPassword'}
            disabled={status.support === 'asksPassword' || automatic.isPending}
            label={t('automatic')}
            onCheckedChange={(on) => automatic.mutate(on)}
          />
        }
      />
      <p className="flex items-start gap-2 px-5 py-3 text-xs text-fg-2">
        <Info size={13} className="mt-0.5 shrink-0 text-fg-3" aria-hidden />
        {status.support === 'development' ? t('development') : t('how')}
      </p>
    </>
  );
}

function statusText(t: ReturnType<typeof useTranslation<'updates'>>['t'], s: UpdateStatusDto, locale: string): string {
  const version = s.available?.version ?? '';
  switch (s.phase) {
    case 'available':
      return s.available?.publishedAt
        ? t('status.availableOn', { version, date: formatShortDate(s.available.publishedAt, locale) })
        : t('status.available', { version });
    case 'downloading':
      return s.totalBytes
        ? t('status.downloading', { version, done: formatBytes(s.downloadedBytes, locale), total: formatBytes(s.totalBytes, locale) })
        : t('status.downloadingUnknown', { version, done: formatBytes(s.downloadedBytes, locale) });
    case 'waiting':
    case 'installing':
      return t(`status.${s.phase}`, { version });
    case 'idle':
    case 'checking':
    case 'upToDate':
      return t(`status.${s.phase}`);
  }
}

function PhaseIcon({ status }: { status: UpdateStatusDto }) {
  const props = { size: 13, 'aria-hidden': true } as const;
  switch (status.phase) {
    case 'upToDate':
      return <CheckCircle2 {...props} className="mt-0.5 shrink-0 text-ok" />;
    case 'available':
      return <CircleArrowUp {...props} className="mt-0.5 shrink-0 text-ok" />;
    case 'idle':
      return <Info {...props} className="mt-0.5 shrink-0" />;
    default:
      return <LoaderCircle {...props} className="loop-spin mt-0.5 shrink-0" />;
  }
}

function Warning({ children, testId, title }: { children: ReactNode; testId: string; title?: string }) {
  return (
    <p role="alert" data-testid={testId} title={title} className="mt-2 flex items-start gap-1.5 text-xs text-warn">
      <AlertTriangle size={13} className="mt-0.5 shrink-0" aria-hidden />
      {children}
    </p>
  );
}

/** Interpolated download bar; indeterminate when the size is unknown. */
function DownloadBar({ fraction, label }: { fraction: number | null; label: string }) {
  const { reduced } = useMotionPreference();
  const value = fraction ?? 0;
  const bar = useSpring(value, progressSpring);
  useEffect(() => {
    if (reduced) bar.jump(value);
    else bar.set(value);
  }, [bar, value, reduced]);
  if (fraction === null) return <IndeterminateBar label={label} />;
  return (
    <span
      className="block h-1.5 overflow-hidden rounded-full bg-hover"
      role="progressbar"
      aria-label={label}
      aria-valuenow={Math.round(value * 100)}
      aria-valuemin={0}
      aria-valuemax={100}
    >
      <motion.span className="block h-full origin-left rounded-full bg-ok" style={{ scaleX: bar }} />
    </span>
  );
}
