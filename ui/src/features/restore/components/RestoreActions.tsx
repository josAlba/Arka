/**
 * Entries to the restore wizard from the panel of a resource in the schematic (SDD §14.9):
 * "Restaurar…" (this resource) and "Restaurar servidor a un momento…" (every resource of its
 * server, with the timeline of lanes).
 */
import { History, RotateCcw } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/design-system/primitives';
import type { ResourceNodeDto } from '@/lib/contracts';
import { restoreResource, restoreServer } from '../entry';

export function RestoreActions({ resource: r, serverName }: { resource: Pick<ResourceNodeDto, 'id' | 'serverId' | 'versionsKept'>; serverName: string }) {
  const { t } = useTranslation();
  const none = r.versionsKept === 0;
  return (
    <div className="flex items-center gap-2 border-t border-border-1 px-5 pt-3">
      <Button size="sm" variant="ghost" icon={<RotateCcw size={13} aria-hidden />} disabled={none} onClick={() => restoreResource(r.serverId, r.id)}>
        {t('restore.entry.restore')}
      </Button>
      <Button size="sm" variant="ghost" icon={<History size={13} aria-hidden />} onClick={() => restoreServer(r.serverId)} title={serverName}>
        {t('restore.entry.restoreServer')}
      </Button>
    </div>
  );
}
