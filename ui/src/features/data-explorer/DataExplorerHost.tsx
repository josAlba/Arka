/**
 * The data explorer (SDD §14.13), mounted once at the root: the progress subscription, the
 * dialog before opening and the explorer window.
 */
import { useExplorerEvents } from '@/lib/ipc-explorer';
import { ExplorerWindow } from './components/ExplorerWindow';
import { PrepareDialog } from './components/PrepareDialog';

export function DataExplorerHost() {
  useExplorerEvents();
  return (
    <>
      <ExplorerWindow />
      <PrepareDialog />
    </>
  );
}
