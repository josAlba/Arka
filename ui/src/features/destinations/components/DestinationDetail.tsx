/**
 * The detail of a destination (SDD §14.4): state, space per task, pending copies, the
 * encryption slot and the actions Probar, Entregar ahora, Expulsar (volumes), Editar, Mover
 * carpeta and Eliminar (with confirmation; "in use" explains why it cannot go).
 */
import { ArrowRightLeft, FolderInput, Gauge, LogOut, Pencil, Play, PlugZap, Shrink, Trash2, TrendingDown, Wrench } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Badge, Button, ConfirmDialog, Dialog, TextInput } from '@/design-system/primitives';
import { FormField } from './FormField';
import { cx } from '@/design-system/cx';
import type { DestinationDto, DestinationKindDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes, formatRelative } from '@/lib/format';
import { useLocale, useNow } from '@/lib/hooks';
import {
  useCompactRepository,
  useRepairRepository,
  useDeliverPendingCopies,
  useDestinationDetail,
  useOpenTransfers,
  useEjectDestination,
  useMoveDestinationRoot,
  useRemoveDestination,
  useTestDestination,
  useTrustDestinationHostKey,
  useUpdateDestination,
} from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { useDestinationsUi } from '../store';
import { HandshakeStrip, type HandshakeState } from '@/features/servers/components/HandshakeStrip';
import { TofuDialog } from '@/features/servers/components/TofuDialog';
import type { HostKeyDto } from '@/lib/contracts';
import { presentedHostKey } from '../model/destinations';
import { StatusLabel } from './DestinationCard';
import { AtRestLock, DestinationIcon } from './DestinationIcon';
import { spaceText, spaceTitle } from '../model/quota';
import { QuotaDialog } from './QuotaDialog';
import { DestinationLimitButton } from '@/features/settings/components/bandwidth/LimitButton';
import { SpaceRing } from './SpaceRing';
import { TransferRow } from './TransferRow';
import { EncryptionSection } from './EncryptionSection';
import { SpeedTierIcon } from './SpeedTierIcon';
import { UnencryptedWarning } from './UnencryptedWarning';
import { mbps, percent } from '../model/speed';

const VOLUME_KINDS: DestinationKindDto[] = ['externalDisk', 'usbStick', 'networkShare'];

function where(d: DestinationDto): string {
  const l = d.location;
  if (l.kind === 'remote') return `${l.access ?? ''}://${l.user ?? ''}@${l.host ?? ''}${l.port ? `:${l.port}` : ''}${l.root}`;
  if (l.kind === 'volume') return l.root ? `/${l.root}` : '/';
  return '~/ArkaBackups';
}

export function DestinationDetail() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const now = useNow(60_000);
  const id = useDestinationsUi((s) => s.detailId);
  const close = useDestinationsUi((s) => s.openDetail);
  const query = useDestinationDetail(id);
  const toast = useToasts((s) => s.push);
  const test = useTestDestination();
  const deliver = useDeliverPendingCopies();
  const compact = useCompactRepository();
  const repair = useRepairRepository();
  const eject = useEjectDestination();
  const remove = useRemoveDestination();
  const move = useMoveDestinationRoot();
  const update = useUpdateDestination();
  const [handshake, setHandshake] = useState<HandshakeState>('idle');
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [moving, setMoving] = useState<string | null>(null);
  const trust = useTrustDestinationHostKey();
  const [presented, setPresented] = useState<HostKeyDto | null>(null);
  const [editing, setEditing] = useState<{ name: string; kind: DestinationKindDto } | null>(null);
  const [quotaOpen, setQuotaOpen] = useState(false);
  const openTransfer = useDestinationsUi((s) => s.openTransfer);
  const transfers = useOpenTransfers();
  const fail = (e: unknown) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) });

  // A different destination starts with a fresh handshake (adjusted while rendering).
  const [seenId, setSeenId] = useState(id);
  if (seenId !== id) {
    setSeenId(id);
    setHandshake('idle');
    setPresented(null);
  }
  const detail = query.data;
  const d = detail?.destination;
  const transfer = d ? transfers.data?.find((x) => x.fromId === d.id || x.toId === d.id) : undefined;

  const runTest = (destinationId: string) => {
    setHandshake('testing');
    test.mutate(
      { destinationId, measure: true },
      {
        onSuccess: (r) => {
          // TOFU: a key not trusted yet is shown to be confirmed, then the test runs again.
          const key = presentedHostKey(r, d?.location.access === 'ftp' ? 'ftp' : 'sftp');
          setPresented(key);
          if (key) {
            setHandshake('idle');
            return;
          }
          setHandshake(r.ok ? 'ok' : 'error');
          const speed = r.ok && r.speedTier ? ` · ${t('speed.measuredNow', { tier: t(`speed.tier.${r.speedTier}`), write: mbps(r.writeBps) ?? 0 })}` : '';
          toast(
            r.ok
              ? { tone: 'ok', text: t('test.ok', { free: formatBytes(r.freeBytes ?? 0, locale) }) + speed }
              : { tone: 'warn', text: t('test.fail', { message: r.message ?? r.code ?? '' }) },
          );
        },
        onError: (e) => {
          setHandshake('error');
          fail(e);
        },
      },
    );
  };

  return (
    <Dialog
      open={id !== null}
      onOpenChange={(open) => !open && close(null)}
      title={d?.name ?? t('detail.title')}
      description={d ? t(`kind.${d.kind}`) : undefined}
      icon={d ? <DestinationIcon kind={d.kind} size={18} /> : undefined}
      size="lg"
    >
      {d && detail && (
        <div className="flex flex-col gap-5" data-testid="destination-detail">
          <div className="flex items-center gap-4">
            <SpaceRing destination={d} size={56} label={spaceTitle(d, t, (n) => formatBytes(n, locale))} />
            <div className="min-w-0 flex-1">
              <StatusLabel destination={d} />
              {d.statusReason && <p className="mt-1 text-sm text-err">{d.statusReason}</p>}
              {!d.mounted && d.statusSince && (
                <p className="mt-1 text-xs text-fg-3">{t('status.disconnectedSince', { when: formatRelative(d.statusSince, now, locale) })}</p>
              )}
              <p className="num mt-1 text-sm text-fg-2" data-testid="destination-detail-space">
                {spaceTitle(d, t, (n) => formatBytes(n, locale))}
                {d.quota ? '' : ` · ${t('card.usedByArka', { size: formatBytes(d.usedByArka, locale) })}`}
              </p>
              {d.quota && (
                <p className={cx('mt-1 text-xs', d.quotaExceeded ? 'text-err' : 'text-fg-3')}>
                  {d.quotaExceeded ? t('quota.badgeExceeded') : t('quota.badge')}: {spaceText(d, t, (n) => formatBytes(n, locale))} ·{' '}
                  {t(d.quota.whenFull === 'freeOldest' ? 'quota.freeOldest' : 'quota.stopAndWarn')}
                </p>
              )}
              <p className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-fg-2" data-testid="destination-detail-speed">
                <SpeedTierIcon speed={d.speed} withLabel />
                {percent(d.speed.availabilityPermille) !== undefined && <span>{t('speed.available', { percent: percent(d.speed.availabilityPermille) })}</span>}
                {percent(d.speed.successPermille) !== undefined && <span>· {t('speed.success', { percent: percent(d.speed.successPermille) })}</span>}
                {d.speed.degraded && (
                  <span className="inline-flex items-center gap-1 text-fg-1" data-testid="speed-degraded">
                    <TrendingDown size={12} aria-hidden />
                    {t('speed.degraded')}
                  </span>
                )}
              </p>
              <p className="mt-1 truncate font-mono text-xs text-fg-3">
                {t('detail.location')}: {where(d)}
                {detail.volume ? ` · ${detail.volume.name} (${detail.volume.fileSystem.toUpperCase()})` : ''}
              </p>
            </div>
          </div>

          {handshake !== 'idle' && <HandshakeStrip state={handshake} serverName={d.name} />}

          <div className="flex flex-wrap gap-2">
            <Button icon={<PlugZap size={14} aria-hidden />} onClick={() => runTest(d.id)}>
              {t('actions.test')}
            </Button>
            <Button
              icon={<Play size={14} aria-hidden />}
              disabled={d.pending === 0}
              onClick={() =>
                deliver.mutate(d.id, {
                  onSuccess: (r) =>
                    toast({
                      tone: 'info',
                      text: r.pending === 0 ? t('toast.nothingPending') : r.disconnected > 0 ? t('toast.waitingConnection') : t('toast.delivering', { count: r.pending }),
                    }),
                  onError: fail,
                })
              }
            >
              {t('actions.deliver')}
            </Button>
            <Button
              icon={<Shrink size={14} aria-hidden />}
              disabled={d.status !== 'connected' || compact.isPending}
              title={t('actions.compactHint')}
              onClick={() =>
                compact.mutate(d.id, {
                  onSuccess: () => toast({ tone: 'info', text: t('toast.compacting', { name: d.name }) }),
                  onError: fail,
                })
              }
              data-testid="destination-compact"
            >
              {t('actions.compact')}
            </Button>
            <Button
              icon={<Wrench size={14} aria-hidden />}
              disabled={d.status !== 'connected' || repair.isPending}
              title={t('actions.repairHint')}
              onClick={() =>
                repair.mutate(d.id, {
                  onSuccess: (r) =>
                    toast({
                      tone: r.stillLost === 0 ? 'ok' : 'warn',
                      text:
                        r.lostChunks === 0
                          ? t('toast.repairNothing', { name: d.name })
                          : r.stillLost === 0
                            ? t('toast.repaired', { count: r.restoredCopies, name: d.name })
                            : r.lockedSources.length > 0
                              ? t('toast.repairLocked', { names: r.lockedSources.join(', ') })
                              : t('toast.repairPartial', { count: r.stillLost }),
                    }),
                  onError: fail,
                })
              }
              data-testid="destination-repair"
            >
              {t('actions.repair')}
            </Button>
            {d.location.kind === 'volume' && d.mounted && (
              <Button
                icon={<LogOut size={14} aria-hidden />}
                onClick={() =>
                  eject.mutate(d.id, {
                    onSuccess: (r) => toast({ tone: r.ejected ? 'ok' : 'warn', text: r.ejected ? t('toast.ejected') : (r.message ?? t('toast.notEjected')) }),
                    onError: fail,
                  })
                }
              >
                {t('actions.eject')}
              </Button>
            )}
            <Button icon={<Pencil size={14} aria-hidden />} onClick={() => setEditing({ name: d.name, kind: d.kind })}>
              {t('actions.edit')}
            </Button>
            <Button icon={<Gauge size={14} aria-hidden />} onClick={() => setQuotaOpen(true)} data-testid="destination-quota">
              {t('quota.action')}
            </Button>
            <DestinationLimitButton destinationId={d.id} name={d.name} />
            <Button
              icon={<ArrowRightLeft size={14} aria-hidden />}
              disabled={transfer !== undefined}
              onClick={() => {
                close(null);
                openTransfer(d.id);
              }}
              data-testid="destination-transfer"
            >
              {t('transfer.menu')}
            </Button>
            {!d.isDefault && (
              <Button icon={<FolderInput size={14} aria-hidden />} onClick={() => setMoving(d.location.root)}>
                {t('actions.move')}
              </Button>
            )}
            {!d.isDefault && (
              <Button variant="danger" icon={<Trash2 size={14} aria-hidden />} onClick={() => setConfirmRemove(true)}>
                {t('actions.remove')}
              </Button>
            )}
          </div>

          {transfer && (
            <section className="rounded-md border border-border-1 p-2" data-testid="destination-transfer-status">
              <h3 className="mb-1 px-2 text-sm font-semibold text-fg-1">{t('transfer.detailTitle')}</h3>
              <TransferRow transfer={transfer} />
            </section>
          )}

          <section>
            <h3 className="mb-2 text-sm font-semibold text-fg-1">{t('detail.plans')}</h3>
            {detail.plans.length === 0 ? (
              <p className="text-sm text-fg-3">{t('detail.plansEmpty')}</p>
            ) : (
              <ul className="divide-y divide-border-1 rounded-md border border-border-1">
                {detail.plans.map((p) => (
                  <li key={p.planId} className="flex items-center gap-3 px-3 py-2 text-sm">
                    <span className="min-w-0 flex-1 truncate">
                      <span className="font-medium text-fg-1">{p.planName}</span>
                      {p.serverName && <span className="text-fg-3"> · {p.serverName}</span>}
                    </span>
                    <Badge tone={p.role === 'primary' ? 'info' : 'neutral'}>{t(p.role === 'primary' ? 'detail.role.primary' : 'detail.role.copy')}</Badge>
                    <span className="num shrink-0 text-right whitespace-nowrap text-fg-2">{t('card.versions', { count: p.versions })}</span>
                    <span className="num w-20 text-right text-fg-3">{formatBytes(p.bytes, locale)}</span>
                    {p.retentionLabel && <span className="hidden w-40 truncate text-xs text-fg-3 lg:inline">{t('detail.retention', { label: p.retentionLabel })}</span>}
                  </li>
                ))}
              </ul>
            )}
          </section>

          <section>
            <h3 className="mb-2 text-sm font-semibold text-fg-1">{t('detail.pending')}</h3>
            {detail.pending.length === 0 ? (
              <p className="text-sm text-fg-3">{t('detail.pendingEmpty')}</p>
            ) : (
              <ul className="flex flex-col gap-1" data-testid="destination-pending">
                {detail.pending.map((c) => (
                  <li key={c.versionId} className={cx('flex items-center gap-3 text-sm', c.state === 'failed' ? 'text-err' : 'text-fg-2')}>
                    <span className="min-w-0 flex-1 truncate">{c.planName}</span>
                    <span className="text-xs text-fg-3">{c.pendingSince ? t('detail.pendingSince', { when: formatRelative(c.pendingSince, now, locale) }) : ''}</span>
                    <span className="num text-xs">{formatBytes(c.bytes, locale)}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>

          <section className="flex flex-col gap-2">
            <h3 className="flex items-center gap-2 text-sm font-semibold text-fg-1">
              {t('detail.encryption')}
              <AtRestLock encrypted={d.encrypted} label={t('card.encrypted')} />
            </h3>
            <UnencryptedWarning destination={d} />
            <EncryptionSection destination={d} />
          </section>
        </div>
      )}

      {d && <QuotaDialog destination={d} open={quotaOpen} onOpenChange={setQuotaOpen} />}
      <TofuDialog
        open={presented !== null}
        onOpenChange={(open) => !open && setPresented(null)}
        host={d?.location.host ?? ''}
        hostKey={presented}
        pending={trust.isPending}
        onTrust={() => {
          if (!d || !presented) return;
          trust.mutate(
            { id: d.id, fingerprint: presented.fingerprint },
            {
              onSuccess: () => {
                setPresented(null);
                toast({ tone: 'ok', text: t('test.hostKeyTrusted') });
                runTest(d.id);
              },
              onError: fail,
            },
          );
        }}
      />
      <ConfirmDialog
        open={confirmRemove}
        onOpenChange={setConfirmRemove}
        title={t('detail.removeTitle', { name: d?.name ?? '' })}
        confirmLabel={t('actions.remove')}
        pending={remove.isPending}
        onConfirm={() =>
          d &&
          remove.mutate(d.id, {
            onSuccess: () => {
              setConfirmRemove(false);
              close(null);
              toast({ tone: 'ok', text: t('toast.removed') });
            },
            onError: (e) => {
              setConfirmRemove(false);
              fail(e);
            },
          })
        }
      >
        {t('detail.removeBody')}
      </ConfirmDialog>

      <Dialog
        open={moving !== null}
        onOpenChange={(open) => !open && setMoving(null)}
        title={t('detail.moveTitle', { name: d?.name ?? '' })}
        size="md"
        footer={
          <Button
            variant="primary"
            disabled={move.isPending}
            onClick={() =>
              d &&
              moving !== null &&
              move.mutate(
                { id: d.id, root: moving },
                {
                  onSuccess: (r) => {
                    setMoving(null);
                    toast({ tone: 'ok', text: t('toast.moved', { count: r.movedFiles }) });
                  },
                  onError: fail,
                },
              )
            }
          >
            {t('detail.moveConfirm')}
          </Button>
        }
      >
        <p className="mb-3 text-sm text-fg-2">{t('detail.moveBody')}</p>
        <FormField label={t('detail.moveField')}>
          <TextInput mono value={moving ?? ''} onChange={(e) => setMoving(e.target.value)} />
        </FormField>
      </Dialog>

      <Dialog
        open={editing !== null}
        onOpenChange={(open) => !open && setEditing(null)}
        title={t('detail.editTitle', { name: d?.name ?? '' })}
        size="md"
        footer={
          <Button
            variant="primary"
            disabled={update.isPending || !editing?.name.trim()}
            onClick={() =>
              d &&
              editing &&
              update.mutate(
                { id: d.id, name: editing.name, kind: editing.kind },
                {
                  onSuccess: () => {
                    setEditing(null);
                    toast({ tone: 'ok', text: t('toast.saved') });
                  },
                  onError: fail,
                },
              )
            }
          >
            {t('detail.save')}
          </Button>
        }
      >
        {editing && (
          <div className="flex flex-col gap-4">
            <FormField label={t('detail.name')}>
              <TextInput value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.target.value })} />
            </FormField>
            {d && d.location.kind === 'volume' && (
              <FormField label={t('detail.kindField')}>
                <div className="flex gap-2" role="radiogroup" aria-label={t('detail.kindField')}>
                  {VOLUME_KINDS.map((k) => (
                    <button
                      key={k}
                      type="button"
                      role="radio"
                      aria-checked={editing.kind === k}
                      onClick={() => setEditing({ ...editing, kind: k })}
                      className={cx(
                        'flex items-center gap-2 rounded-md border px-3 py-2 text-sm',
                        editing.kind === k ? 'border-info bg-[var(--tint-info)] text-fg-1' : 'border-border-1 text-fg-2 hover:border-border-2',
                      )}
                    >
                      <DestinationIcon kind={k} size={15} />
                      {t(`kind.${k}`)}
                    </button>
                  ))}
                </div>
              </FormField>
            )}
          </div>
        )}
      </Dialog>
    </Dialog>
  );
}
