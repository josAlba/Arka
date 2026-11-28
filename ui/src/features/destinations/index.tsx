/**
 * The Destinos screen (SDD §14.4): cards grouped En este Mac / Discos y pendrives / Red / Nube
 * (Nube: "próximamente"), "Nuevo destino", "Entregar ahora" for every pending copy, the detail
 * of a destination and its wizard.
 */
import { Cloud, Plus, Send } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Badge, Button } from '@/design-system/primitives';
import { errorText } from '@/lib/errors';
import { useDeliverPendingCopies, useDestinations } from '@/lib/ipc-destinations';
import { LoadError } from '@/shell/LoadError';
import { Screen } from '@/shell/Screen';
import { useToasts } from '@/shell/toasts';
import { DestinationCard } from './components/DestinationCard';
import { groupDestinations } from './model/destinations';
import { useDestinationsUi } from './store';

export default function DestinationsScreen() {
  const { t } = useTranslation('destinations');
  const { t: tr } = useTranslation();
  const query = useDestinations();
  const openDetail = useDestinationsUi((s) => s.openDetail);
  const openWizard = useDestinationsUi((s) => s.openWizard);
  const openTransfer = useDestinationsUi((s) => s.openTransfer);
  const deliver = useDeliverPendingCopies();
  const toast = useToasts((s) => s.push);
  const list = query.data ?? [];
  const pending = list.reduce((s, d) => s + d.pending, 0);
  let index = 0;

  return (
    <Screen
      title={t('screen.title')}
      summary={
        <>
          <span>{t('screen.subtitle')}</span>
          <span className="num">{t('screen.count', { count: list.length })}</span>
          {pending > 0 && <Badge tone="warn">{t('card.pending', { count: pending })}</Badge>}
        </>
      }
      actions={
        <>
          {pending > 0 && (
            <Button
              icon={<Send size={14} aria-hidden />}
              onClick={() =>
                deliver.mutate(undefined, {
                  onSuccess: (r) =>
                    toast({ tone: 'info', text: r.disconnected > 0 && r.pending === 0 ? t('toast.waitingConnection') : t('toast.delivering', { count: r.pending }) }),
                  onError: (e) => toast({ tone: 'err', text: tr('toast.commandFailed', { message: errorText(tr, e) }) }),
                })
              }
            >
              {t('actions.deliver')}
            </Button>
          )}
          <Button variant="primary" icon={<Plus size={14} aria-hidden />} onClick={() => openWizard()}>
            {t('screen.add')}
          </Button>
        </>
      }
    >
      {query.isError ? (
        <LoadError error={query.error} onRetry={() => void query.refetch()} />
      ) : (
        <div className="flex flex-col gap-8" data-testid="destinations-screen">
          {groupDestinations(list).map(({ group, items }) => (
            <section key={group} aria-labelledby={`dest-group-${group}`}>
              <h2 id={`dest-group-${group}`} className="mb-3 text-xs font-semibold tracking-wide text-fg-3 uppercase">
                {t(`groups.${group}`)}
              </h2>
              {items.length === 0 ? (
                <p className="flex items-center gap-2 rounded-node border border-dashed border-border-1 px-4 py-5 text-sm text-fg-3">
                  {group === 'cloud' && <Cloud size={16} aria-hidden />}
                  {group === 'cloud' ? (
                    <>
                      {t('groups.cloudEmpty')} <Badge tone="neutral">{tr('common.comingSoon')}</Badge>
                    </>
                  ) : group === 'drives' ? (
                    t('groups.drivesEmpty')
                  ) : (
                    t('groups.networkEmpty')
                  )}
                </p>
              ) : (
                <div className="grid grid-cols-[repeat(auto-fill,minmax(300px,1fr))] gap-3">
                  {items.map((d) => (
                    <DestinationCard key={d.id} destination={d} index={index++} onOpen={() => openDetail(d.id)} onTransfer={() => openTransfer(d.id)} />
                  ))}
                </div>
              )}
            </section>
          ))}
        </div>
      )}
    </Screen>
  );
}
