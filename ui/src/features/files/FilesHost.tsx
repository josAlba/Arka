/**
 * The server file explorer (SDD §14.12), mounted once at the root: the `files://transfers`
 * subscription and the explorer window.
 */
import { useTransferEvents } from '@/lib/ipc-files';
import { FileExplorerWindow } from './components/FileExplorerWindow';

export function FilesHost() {
  useTransferEvents();
  return <FileExplorerWindow />;
}
