/**
 * "Límite de velocidad" of one destination or server (SDD §10.17): its current limit in words
 * and a button that opens the editor. Used by the destination panel and the server editor.
 */
import { Gauge } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import { useLocale } from '@/lib/hooks';
import { useBandwidth } from '@/lib/ipc-bandwidth';
import { BandwidthDialog } from './BandwidthDialog';
import { describeNow, describePolicy } from './describe';
import { useBandwidthSave } from './useBandwidthSave';

export function DestinationLimitButton({ destinationId, name }: { destinationId: string; name: string }) {
  const { t } = useTranslation();
  const row = useBandwidth().data?.destinations.find((d) => d.destinationId === destinationId);
  const { save, pending } = useBandwidthSave();
  const [open, setOpen] = useState(false);
  if (!row?.limitable) return null;
  return (
    <>
      <Button icon={<Gauge size={14} aria-hidden />} onClick={() => setOpen(true)} data-testid="destination-bandwidth">
        {t('settings.bandwidth.title')}
      </Button>
      <BandwidthDialog
        open={open}
        onOpenChange={setOpen}
        title={t('settings.bandwidth.dialogTitle', { name })}
        policy={row.policy}
        pending={pending}
        onSave={(policy) => save({ kind: 'destination', id: destinationId }, policy, false, () => setOpen(false))}
      />
    </>
  );
}

export function ServerLimitFields({ serverId, name }: { serverId: string | null; name: string }) {
  const { t } = useTranslation();
  const locale = useLocale();
  const row = useBandwidth().data?.servers.find((s) => s.serverId === serverId);
  const { save, pending } = useBandwidthSave();
  const [open, setOpen] = useState(false);
  return (
    <section aria-labelledby="server-bandwidth" className="flex flex-col gap-2 rounded-lg border border-border-1 p-3.5" data-testid="server-bandwidth">
      <h3 id="server-bandwidth" className="flex items-center gap-2 text-sm font-semibold text-fg-1">
        <Gauge size={14} className="text-fg-3" aria-hidden />
        {t('settings.bandwidth.title')}
      </h3>
      {!serverId ? (
        <p className="text-xs text-fg-3">{t('settings.bandwidth.serverSaveFirst')}</p>
      ) : row && !row.limitable ? (
        <p className="text-xs text-fg-3">{t('settings.bandwidth.localNever')}</p>
      ) : row ? (
        <div className="flex items-center justify-between gap-3">
          <p className="text-xs text-fg-2">
            {describePolicy(row.policy, t, locale)}
            {row.policy ? ` · ${describeNow(row.now, t, locale)}` : ''}
          </p>
          <Button size="sm" onClick={() => setOpen(true)}>
            {t('settings.network.edit')}
          </Button>
          <BandwidthDialog
            open={open}
            onOpenChange={setOpen}
            title={t('settings.bandwidth.dialogTitle', { name })}
            policy={row.policy}
            applyToDatabases={row.applyToDatabases}
            pending={pending}
            onSave={(policy, applyToDatabases) => save({ kind: 'server', id: serverId }, policy, applyToDatabases, () => setOpen(false))}
          />
        </div>
      ) : null}
    </section>
  );
}
