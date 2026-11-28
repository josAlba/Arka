/** "Explorar ficheros" in the server panel (a slot of `ServerPanel`, SDD §14.12). */
import { FolderSearch } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { ServerPanelAction, type ServerPanelSlotProps } from '@/features/schematic/components/panel/server/slotKit';
import { explorerAccess, exploreFiles } from '../entry';

export function ExploreFilesAction({ ctx }: ServerPanelSlotProps) {
  const { t } = useTranslation('files');
  const access = explorerAccess(ctx.node.accesses);
  return (
    <ServerPanelAction
      primary
      icon={<FolderSearch size={14} />}
      label={t('entry.open')}
      disabledReason={access ? null : t('entry.noAccess')}
      onClick={() => {
        if (!access) return;
        ctx.close();
        exploreFiles(ctx.serverId, undefined, access);
      }}
    />
  );
}
