/**
 * The copies of a version in the Registro (SDD §8.1 "Copias"): one per destination of its task
 * with its state as icon + text ("Este Mac ✓ · Pendrive azul ⏳ pendiente · …"), and
 * "Entregar ahora" for the pending ones. Only drawn when the version lives in more than
 * Este Mac (with only Este Mac nothing changes).
 */
import { CheckCircle2, CircleSlash, Clock, Send, TriangleAlert, XCircle } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button } from '@/design-system/primitives';
import { TONE_COLOR } from '@/design-system/tone';
import type { VersionCopyDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import { useDeliverPendingCopies } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { AtRestLock, DestinationIcon } from './DestinationIcon';
import { COPY_TONE as TONE, copyState } from '../model/copies';

const ICON = { available: CheckCircle2, pending: Clock, missing: TriangleAlert, corrupt: XCircle, failed: XCircle, deleted: CircleSlash } as const;

/** The compact strip of a registry row: one icon per destination with its state. */
export function CopiesStrip({ copies, dim }: { copies: readonly VersionCopyDto[]; dim?: boolean }) {
  const { t } = useTranslation('destinations');
  const label = copies.map((c) => t('registry.copyAria', { name: c.destinationName, state: t(`registry.state.${copyState(c.state)}`) })).join(' · ');
  return (
    <span className={cx('flex items-center gap-1.5', dim && 'opacity-55')} role="img" aria-label={label} title={label} data-testid="copies-strip">
      {copies.map((c) => {
        const state = copyState(c.state);
        const Icon = ICON[state];
        return (
          <span key={c.destinationId} className="relative inline-flex text-fg-3" data-copy-state={state}>
            <DestinationIcon kind={c.kind} size={12} />
            <Icon size={8} strokeWidth={3} aria-hidden className="absolute -right-1 -bottom-1 rounded-full bg-bg-0" style={{ color: TONE_COLOR[TONE[state]] }} />
          </span>
        );
      })}
    </span>
  );
}

/** The "Copias" block of the expanded version. */
export function CopiesList({ copies }: { copies: readonly VersionCopyDto[] }) {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const deliver = useDeliverPendingCopies();
  const toast = useToasts((s) => s.push);
  return (
    <div className="min-w-0" data-testid="version-copies">
      <p className="text-[11px] text-fg-3">{t('registry.copies')}</p>
      <ul className="mt-1.5 flex flex-col gap-1">
        {copies.map((c) => {
          const state = copyState(c.state);
          const Icon = ICON[state];
          const when = state === 'pending' ? c.pendingSince : c.storedAt;
          return (
            <li key={c.destinationId} className="flex min-w-0 items-center gap-2 text-xs" data-copy={c.destinationId} data-copy-state={state}>
              <span className="grid size-6 shrink-0 place-items-center rounded-full bg-bg-2 text-fg-2 ring-1 ring-border-1">
                <DestinationIcon kind={c.kind} size={12} />
              </span>
              <span className="truncate font-medium text-fg-1">{c.destinationName}</span>
              {c.role === 'copy' && <span className="text-fg-3">· {t('schematic.copyLabel')}</span>}
              <AtRestLock encrypted={c.encrypted} label={t('card.encrypted')} />
              <span className="flex shrink-0 items-center gap-1" style={{ color: TONE_COLOR[TONE[state]] }}>
                <Icon size={12} aria-hidden />
                <span>{t(`registry.state.${state}`)}</span>
              </span>
              <span className="num min-w-0 truncate text-fg-3" title={c.message ?? c.localPath ?? undefined}>
                {[c.storedBytes !== undefined ? formatBytes(c.storedBytes, locale) : null, when ? formatRelative(when, now, locale) : null, c.message]
                  .filter(Boolean)
                  .join(' · ')}
              </span>
              {state === 'pending' && (
                <Button
                  size="sm"
                  className="ml-2 shrink-0"
                  icon={<Send size={12} aria-hidden />}
                  disabled={deliver.isPending}
                  onClick={() =>
                    deliver.mutate(c.destinationId, {
                      onSuccess: (r) =>
                        toast({
                          tone: 'info',
                          text: r.disconnected > 0 && r.pending === 0 ? t('toast.waitingConnection') : t('toast.delivering', { count: Math.max(1, r.pending) }),
                        }),
                      onError: (e) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) }),
                    })
                  }
                >
                  {t('registry.deliver')}
                </Button>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
