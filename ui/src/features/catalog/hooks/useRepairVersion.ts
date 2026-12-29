/**
 * "Reparar" (SDD §10.8): looks again for the bad copies of a version and writes them again from
 * another destination. What it did goes to a toast; when no sound copy is left, the dialog
 * "No se puede reparar" (`LostVersionHost`) offers a full copy or going on without it.
 */
import { useTranslation } from 'react-i18next';
import type { VersionDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { useRepairVersion as useRepairMutation } from '@/lib/ipc-destinations';
import { useToasts } from '@/shell/toasts';
import { needsRepair, repairNotes, repairTone } from '../model/repair';
import { useCatalogUi } from '../store';

export function useRepairVersion(v: VersionDto) {
  const { t, i18n } = useTranslation();
  const toast = useToasts((s) => s.push);
  const openLost = useCatalogUi((s) => s.openLost);
  const mutation = useRepairMutation();
  const list = (names: string[]) => new Intl.ListFormat(i18n.language, { type: 'conjunction' }).format(names);
  return {
    available: needsRepair(v),
    pending: mutation.isPending,
    repair: () =>
      // The promise, not `mutate` callbacks: the row may unmount (virtualized list) meanwhile.
      void mutation.mutateAsync(v.id).then(
        (r) => {
          if (r.unrecoverable) openLost({ ...v, status: r.status });
          else toast({ tone: repairTone(r), text: repairNotes(r).map((n) => t(`ops.repair.${n.key}`, { names: list(n.names) })).join(' · '), ttlMs: 7_000 });
        },
        (e: unknown) => toast({ tone: 'err', text: t('ops.repair.failed', { message: errorText(t, e) }) }),
      ),
  };
}
