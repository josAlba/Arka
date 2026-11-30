/**
 * The space of the deduplicated repository of a destination (SDD §14.4, ADR-013 §5): what it
 * really takes (physical) against the sum of the versions it keeps (logical), the savings, and
 * what a compaction would free. `DedupSpaceSection` is the section *Copias incrementales* of the
 * destination panel, with "Compactar ahora" and "Reparar"; `DedupSpaceLine`, one line of its card.
 */
import { Layers, Shrink, Wrench } from 'lucide-react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { Button, Skeleton } from '@/design-system/primitives';
import { tonesOf } from '@/design-system/identity';
import { useTheme } from '@/design-system/useTheme';
import type { DedupRepositoryDto } from '@/bindings';
import type { DestinationDto } from '@/lib/contracts-destinations';
import { errorText } from '@/lib/errors';
import { formatBytes } from '@/lib/format';
import { useLocale } from '@/lib/hooks';
import { usePlans } from '@/lib/ipc';
import { useCompactRepository, useDedupRepository, useRepairRepository } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { formatFactor, savingsFactor, showsGarbage } from '../model';

/** "Ocupa 310 GB · guarda 4,1 TB de versiones · ahorro ×13". */
function spaceSummary(repo: DedupRepositoryDto, t: TFunction<'incremental'>, size: (n: number) => string, locale: string): string {
  const parts: string[] = [];
  if (repo.physicalBytes !== null) parts.push(t('space.physical', { size: size(repo.physicalBytes) }));
  parts.push(t('space.logical', { size: size(repo.logicalBytes) }));
  const factor = repo.physicalBytes !== null ? savingsFactor(repo.physicalBytes, repo.logicalBytes) : undefined;
  if (factor !== undefined) parts.push(t('space.savings', { factor: formatFactor(factor, locale) }));
  return parts.join(' · ');
}

/** One line of the card of a destination that keeps incremental versions. */
export function DedupSpaceLine({ destination: d }: { destination: DestinationDto }) {
  const { t } = useTranslation('incremental');
  const locale = useLocale();
  const repo = useDedupRepository(d.id, d.status === 'connected');
  const data = repo.data;
  if (!data) return null;
  const size = (n: number) => formatBytes(n, locale);
  return (
    <p className="num flex min-w-0 items-center gap-1.5 text-xs text-fg-2" data-testid={`destination-dedup-line-${d.id}`}>
      <Layers size={12} aria-hidden className="shrink-0 text-info" />
      <span className="truncate" title={t('space.hint')}>
        {spaceSummary(data, t, size, locale)}
        {data.garbageBytes !== null && showsGarbage(data.garbageBytes) && <span className="text-fg-3"> · {t('space.garbage', { size: size(data.garbageBytes) })}</span>}
      </span>
    </p>
  );
}

/** The section *Copias incrementales* of the destination panel (only when it keeps some). */
export function DedupSpaceSection({ destination: d }: { destination: DestinationDto }) {
  const { t } = useTranslation('incremental');
  const { t: td } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const locale = useLocale();
  const repo = useDedupRepository(d.id);
  const compact = useCompactRepository();
  const repair = useRepairRepository();
  const toast = useToasts((s) => s.push);
  const fail = (e: unknown) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) });
  const size = (n: number) => formatBytes(n, locale);

  if (repo.isPending) {
    return (
      <section aria-label={t('space.title')} aria-busy className="rounded-md border border-border-1 bg-bg-2/60 px-4 py-3">
        <Skeleton className="h-4 w-48" />
        <span className="sr-only">{t('space.loading')}</span>
      </section>
    );
  }
  const data = repo.data;
  if (!data) return null;
  const connected = d.status === 'connected';

  return (
    <section aria-labelledby="dedup-space-title" className="flex flex-col gap-3 rounded-md border border-border-1 bg-bg-2/60 px-4 py-3" data-testid="destination-dedup">
      <div className="flex items-center gap-2">
        <Layers size={14} aria-hidden className="text-info" />
        <h3 id="dedup-space-title" className="text-sm font-semibold text-fg-1">
          {t('space.title')}
        </h3>
        <span className="text-xs text-fg-3">{t('space.versions', { count: data.versions })}</span>
      </div>
      <div>
        <p className="num text-sm text-fg-1" data-testid="destination-dedup-summary">
          {spaceSummary(data, t, size, locale)}
        </p>
        {data.physicalBytes === null ? (
          <p className="mt-1 text-xs text-fg-3">{t('space.unavailable')}</p>
        ) : (
          <p className="mt-1 text-xs text-fg-3" data-testid="destination-dedup-garbage">
            {data.garbageBytes !== null && showsGarbage(data.garbageBytes) ? `${t('space.garbage', { size: size(data.garbageBytes) })} · ${t('space.compactHint')}` : t('space.noGarbage')}
          </p>
        )}
      </div>
      {data.physicalBytes !== null && data.plans.length > 0 && <PlanShares repo={data} />}
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          icon={<Shrink size={13} aria-hidden />}
          disabled={!connected || compact.isPending}
          title={td('actions.compactHint')}
          onClick={() =>
            compact.mutate(d.id, {
              onSuccess: () => toast({ tone: 'info', text: td('toast.compacting', { name: d.name }) }),
              onError: fail,
            })
          }
          data-testid="destination-compact"
        >
          {td('actions.compact')}
        </Button>
        <Button
          size="sm"
          icon={<Wrench size={13} aria-hidden />}
          disabled={!connected || repair.isPending}
          title={td('actions.repairHint')}
          onClick={() =>
            repair.mutate(d.id, {
              onSuccess: (r) =>
                toast({
                  tone: r.stillLost === 0 ? 'ok' : 'warn',
                  text:
                    r.lostChunks === 0
                      ? td('toast.repairNothing', { name: d.name })
                      : r.stillLost === 0
                        ? td('toast.repaired', { count: r.restoredCopies, name: d.name })
                        : r.lockedSources.length > 0
                          ? td('toast.repairLocked', { names: r.lockedSources.join(', ') })
                          : td('toast.repairPartial', { count: r.stillLost }),
                }),
              onError: fail,
            })
          }
          data-testid="destination-repair"
        >
          {td('actions.repair')}
        </Button>
      </div>
    </section>
  );
}

/** "Espacio por tarea": a bar stacked in the identity colours of their servers, and the list. */
function PlanShares({ repo }: { repo: DedupRepositoryDto }) {
  const { t } = useTranslation('incremental');
  const locale = useLocale();
  const { theme } = useTheme();
  const plans = usePlans();
  const total = repo.plans.reduce((s, p) => s + (p.attributedBytes ?? 0), 0);
  const colorOf = (planId: string) => tonesOf(plans.data?.find((p) => p.id === planId)?.serverIdentity, theme).base;
  const size = (n: number) => formatBytes(n, locale);
  return (
    <div>
      <p className="text-[11px] text-fg-3">{t('space.plans')}</p>
      {total > 0 && (
        <div className="mt-1.5 flex h-2 overflow-hidden rounded-full bg-[var(--ring-track)]" aria-hidden>
          {repo.plans.map((p) => (
            <span key={p.planId} className="h-full" style={{ flexGrow: p.attributedBytes ?? 0, background: colorOf(p.planId) }} />
          ))}
        </div>
      )}
      <ul className="mt-2 flex flex-col gap-1">
        {repo.plans.map((p) => (
          <li key={p.planId} className="flex min-w-0 items-center gap-2 text-xs">
            <span aria-hidden className="size-2 shrink-0 rounded-full" style={{ background: colorOf(p.planId) }} />
            <span className="min-w-0 flex-1 truncate text-fg-1">{p.planName}</span>
            <span className="num shrink-0 text-fg-3">
              {t('space.planRow', { attributed: size(p.attributedBytes ?? 0), versions: p.versions, logical: size(p.logicalBytes) })}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}
