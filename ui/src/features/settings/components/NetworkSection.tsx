/**
 * Ajustes → Red (SDD §10.17): the general bandwidth limit and the limit of every network
 * destination and server, each with its time windows. A transfer follows the strictest limit
 * that applies to it; this computer and its local disks are never limited.
 */
import { Gauge, HardDrive, Server } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Skeleton } from '@/design-system/primitives';
import type { BandwidthPolicyDto } from '@/bindings';
import { useLocale } from '@/lib/hooks';
import { useBandwidth } from '@/lib/ipc-bandwidth';
import { BandwidthDialog } from './bandwidth/BandwidthDialog';
import { describeNow, describePolicy } from './bandwidth/describe';
import { useBandwidthSave, type BandwidthTarget } from './bandwidth/useBandwidthSave';
import { Row, Section } from './Section';

interface Editing {
  target: BandwidthTarget;
  title: string;
  policy: BandwidthPolicyDto | null;
  applyToDatabases?: boolean;
}

export function NetworkSection() {
  const { t } = useTranslation();
  const locale = useLocale();
  const bandwidth = useBandwidth();
  const { save, pending } = useBandwidthSave();
  const [editing, setEditing] = useState<Editing | null>(null);
  const data = bandwidth.data;
  const destinations = data?.destinations.filter((d) => d.limitable) ?? [];
  const servers = data?.servers.filter((s) => s.limitable) ?? [];

  return (
    <Section id="network" title={t('settings.network.title')}>
      <Row
        label={t('settings.network.general')}
        hint={
          <>
            {t('settings.network.generalHint')}
            {data && (
              <span className="mt-1 block text-fg-2" data-testid="bandwidth-general-summary">
                {describePolicy(data.general, t, locale)} · {describeNow(data.generalNow, t, locale)}
              </span>
            )}
          </>
        }
        control={
          <Button
            size="sm"
            icon={<Gauge size={13} aria-hidden />}
            disabled={!data}
            onClick={() => data && setEditing({ target: { kind: 'general' }, title: t('settings.bandwidth.generalTitle'), policy: data.general })}
            data-testid="bandwidth-general-edit"
          >
            {t('settings.network.edit')}
          </Button>
        }
      />
      <Row label={t('settings.network.others')} hint={t('settings.network.othersHint')} stacked>
        {!data ? (
          <Skeleton className="mt-1 h-24 rounded-sm" />
        ) : destinations.length + servers.length === 0 ? (
          <p className="mt-1 text-xs text-fg-3">{t('settings.network.none')}</p>
        ) : (
          <ul className="mt-1 flex flex-col divide-y divide-border-1 rounded-sm border border-border-1">
            {destinations.map((d) => (
              <LimitRow
                key={`d-${d.destinationId}`}
                icon={<HardDrive size={14} aria-hidden />}
                name={d.name}
                summary={`${describePolicy(d.policy, t, locale)}${d.policy ? ` · ${describeNow(d.now, t, locale)}` : ''}`}
                onEdit={() =>
                  setEditing({
                    target: { kind: 'destination', id: d.destinationId },
                    title: t('settings.bandwidth.dialogTitle', { name: d.name }),
                    policy: d.policy,
                  })
                }
              />
            ))}
            {servers.map((s) => (
              <LimitRow
                key={`s-${s.serverId}`}
                icon={<Server size={14} aria-hidden />}
                name={s.name}
                summary={`${describePolicy(s.policy, t, locale)}${s.policy ? ` · ${describeNow(s.now, t, locale)}` : ''}`}
                onEdit={() =>
                  setEditing({
                    target: { kind: 'server', id: s.serverId },
                    title: t('settings.bandwidth.dialogTitle', { name: s.name }),
                    policy: s.policy,
                    applyToDatabases: s.applyToDatabases,
                  })
                }
              />
            ))}
          </ul>
        )}
      </Row>
      <BandwidthDialog
        open={editing !== null}
        onOpenChange={(open) => !open && setEditing(null)}
        title={editing?.title ?? ''}
        policy={editing?.policy ?? null}
        {...(editing?.applyToDatabases !== undefined ? { applyToDatabases: editing.applyToDatabases } : {})}
        pending={pending}
        onSave={(policy, applyToDatabases) => editing && save(editing.target, policy, applyToDatabases, () => setEditing(null))}
      />
    </Section>
  );
}

function LimitRow({ icon, name, summary, onEdit }: { icon: React.ReactNode; name: string; summary: string; onEdit: () => void }) {
  const { t } = useTranslation();
  return (
    <li className="flex items-center gap-3 px-3 py-2.5">
      <span className="shrink-0 text-fg-3">{icon}</span>
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm text-fg-1">{name}</p>
        <p className="truncate text-xs text-fg-3">{summary}</p>
      </div>
      <Button size="sm" variant="ghost" onClick={onEdit} aria-label={`${t('settings.network.edit')} · ${name}`}>
        {t('settings.network.edit')}
      </Button>
    </li>
  );
}
