/**
 * One alert (SDD §14.14): the icon of its kind in the colour of its severity (with text,
 * never colour alone), the identity of its server, title, reason, when ("4 veces desde
 * ayer 03:15"), its state and the actions that apply. Shared by the dropdown (compact) and
 * the full view.
 */
import { AlertTriangle, CheckCircle2, Info, XCircle } from 'lucide-react';
import { motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { reduced as reducedPreset, stateCrossfade } from '@/design-system/motion';
import { Button } from '@/design-system/primitives';
import { TONE_COLOR } from '@/design-system/tone';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import type { AlertDto } from '@/lib/contracts-alerts';
import { formatDateTime, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useServerIdentity } from '@/shell/identity';
import { IdentityMark } from '@/shell/IdentityMark';
import { alertTexts, severityTone } from '../model/text';
import { useAlertActions } from './useAlertActions';

function SeverityIcon({ alert }: { alert: AlertDto }) {
  const { t } = useTranslation('alerts');
  const tone = alert.state === 'resolved' ? 'ok' : severityTone(alert.severity);
  const Icon = alert.state === 'resolved' ? CheckCircle2 : alert.severity === 'critical' ? XCircle : alert.severity === 'warning' ? AlertTriangle : Info;
  const label = alert.state === 'resolved' ? t('state.resolvedAuto', { when: '' }).trim() : t(`severity.${alert.severity}`);
  return <Icon size={16} style={{ color: TONE_COLOR[tone] }} aria-label={label} role="img" className="mt-0.5 shrink-0" />;
}

export function AlertItem({ alert, compact = false, focused = false }: { alert: AlertDto; compact?: boolean; focused?: boolean }) {
  const { t } = useTranslation('alerts');
  const locale = useLocale();
  const now = useNow(30_000);
  const { reduced } = useMotionPreference();
  const server = useServerIdentity(alert.serverId);
  const { title, reason } = alertTexts(t, alert, locale);
  const actions = useAlertActions(alert);
  const resolved = alert.state === 'resolved';
  const when =
    alert.count > 1
      ? t('state.times', { count: alert.count, since: formatDateTime(alert.firstAt, locale) })
      : formatRelative(alert.lastAt, now, locale);
  const stateText = resolved
    ? t(alert.resolvedBy === 'manual' ? 'state.resolvedManual' : 'state.resolvedAuto', { when: alert.resolvedAt ? formatRelative(alert.resolvedAt, now, locale) : '' })
    : t('state.open');
  return (
    <motion.div
      animate={{ opacity: resolved ? 0.72 : 1 }}
      transition={reduced ? reducedPreset : stateCrossfade}
      data-testid={`alert-${alert.id}`}
      data-kind={alert.kind}
      data-state={alert.state}
      data-read={alert.read ? 'true' : 'false'}
      className={cx(
        'group relative flex gap-3 rounded-md py-2.5 pr-3 transition-colors',
        compact ? 'pl-4 hover:bg-hover' : 'border border-border-1 bg-bg-2 pl-5',
        focused && 'ring-2 ring-[var(--info)]',
      )}
    >
      {!alert.read && (
        <span className="absolute top-[15px] left-1.5 size-1.5 rounded-full bg-[var(--info)]" aria-label={t('state.unread')} role="img" />
      )}
      <SeverityIcon alert={alert} />
      {server && <IdentityMark identity={server.identity} accesses={server.accesses} size={compact ? 20 : 24} />}
      <div className="min-w-0 flex-1">
        <p className={cx('truncate text-sm', alert.read ? 'text-fg-1' : 'font-semibold text-fg-1')} title={title}>
          {title}
        </p>
        {reason && <p className={cx('text-xs text-fg-2', compact ? 'truncate' : 'line-clamp-2')}>{reason}</p>}
        <p className="mt-1 flex flex-wrap items-center gap-x-2 text-[11px] text-fg-3">
          <span className="num">{when}</span>
          <span aria-hidden>·</span>
          <span style={{ color: resolved ? TONE_COLOR.ok : undefined }}>{stateText}</span>
        </p>
        {!compact && actions.length > 0 && (
          <div className="mt-2 flex flex-wrap gap-1.5">
            {actions.map((a) => (
              <Button key={a.id} size="sm" variant={a.id === 'view' ? 'secondary' : 'ghost'} icon={a.icon} disabled={a.pending} onClick={a.run} data-testid={`alert-action-${a.id}`}>
                {a.label}
              </Button>
            ))}
          </div>
        )}
      </div>
      {compact && actions[0] && (
        <Button size="sm" variant="ghost" className="shrink-0 self-center" onClick={actions[0].run} data-testid="alert-action-view">
          {actions[0].label}
        </Button>
      )}
    </motion.div>
  );
}
