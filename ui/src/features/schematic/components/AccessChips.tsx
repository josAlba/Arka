import { Container, Database, FolderUp, HardDrive, KeyRound, Layers, Zap } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { AccessKind } from '@/lib/contracts';

const ICON: Record<AccessKind, typeof Database> = {
  mysql: Database,
  postgres: Database,
  sftp: KeyRound,
  ftp: FolderUp,
  local: HardDrive,
  docker: Container,
  mongo: Layers,
  redis: Zap,
};

export function AccessChips({ accesses }: { accesses: AccessKind[] }) {
  const { t } = useTranslation();
  return (
    <ul className="flex items-center gap-1">
      {accesses.map((a) => {
        const Icon = ICON[a];
        return (
          <li
            key={a}
            className="inline-flex h-5 items-center gap-1 rounded-[6px] border border-border-1 px-1.5 text-[11px] font-medium text-fg-2"
          >
            <Icon size={11} aria-hidden className="text-fg-3" />
            {t(`access.${a}`)}
          </li>
        );
      })}
    </ul>
  );
}
