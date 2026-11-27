import { Container, Database, FolderUp, HardDrive, KeyRound } from 'lucide-react';
import type { FormAccessKind } from '../model/form';

/** Same icons as the schematic's access chips. */
export const ACCESS_ICON: Record<FormAccessKind, typeof Database> = {
  mysql: Database,
  postgres: Database,
  sftp: KeyRound,
  ftp: FolderUp,
  local: HardDrive,
  docker: Container,
};
