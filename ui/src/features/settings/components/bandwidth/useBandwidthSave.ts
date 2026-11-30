/** Saves a bandwidth policy with the toasts of success and failure. */
import { useTranslation } from 'react-i18next';
import type { BandwidthPolicyDto } from '@/bindings';
import { errorText } from '@/lib/errors';
import { useSetDestinationBandwidth, useSetGlobalBandwidth, useSetServerBandwidth } from '@/lib/ipc-bandwidth';
import { useToasts } from '@/shell/toasts';

export type BandwidthTarget = { kind: 'general' } | { kind: 'destination'; id: string } | { kind: 'server'; id: string };

export function useBandwidthSave() {
  const { t } = useTranslation();
  const toast = useToasts((s) => s.push);
  const general = useSetGlobalBandwidth();
  const destination = useSetDestinationBandwidth();
  const server = useSetServerBandwidth();
  const pending = general.isPending || destination.isPending || server.isPending;
  const save = (target: BandwidthTarget, policy: BandwidthPolicyDto | null, applyToDatabases: boolean, done?: () => void) => {
    const handlers = {
      onSuccess: () => {
        toast({ tone: 'ok', text: policy ? t('settings.network.saved') : t('settings.network.removed') });
        done?.();
      },
      onError: (e: unknown) => toast({ tone: 'err', text: t('settings.network.failed', { message: errorText(t, e) }) }),
    };
    if (target.kind === 'general') general.mutate(policy, handlers);
    else if (target.kind === 'destination') destination.mutate({ destinationId: target.id, policy }, handlers);
    else server.mutate({ serverId: target.id, policy, applyToDatabases }, handlers);
  };
  return { save, pending };
}
