/**
 * «Servidores ▾» in the top bar (SDD §14.2): one entry for the views that work on the servers —
 * the server list, Git, Bases de datos and Contenedores — plus «Explorador de ficheros…» and
 * «Terminal…», which ask for the server (or open the only one that can). It wears the sliding
 * "you are here" mark whenever the current view is one of its submenu.
 */
import * as Menu from '@radix-ui/react-dropdown-menu';
import { Boxes, Check, ChevronDown, Database, FolderSearch, GitBranch, Server, SquareTerminal, type LucideIcon } from 'lucide-react';
import { motion } from 'motion/react';
import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { quick, reduced as reducedPreset } from '@/design-system/motion';
import { useMotionPreference } from '@/design-system/useMotionPreference';
import { navEntryOf, navigate, useRoute } from '@/app/router';
import { useContainersVisible } from '@/features/containers/hooks/useContainersVisible';
import { useDatabasesVisible } from '@/features/databases/hooks';
import { useGitVisible } from '@/features/git/useGitVisible';
import { exploreFiles } from '@/features/files/entry';
import { openTerminal, useTerminalTargets } from '@/features/terminal/entry';
import { useServers } from '@/lib/ipc';
import { NavIndicator } from './NavIndicator';
import { ServerPickerDialog } from './ServerPickerDialog';
import { soleCandidate, toolCandidates, useServerPicker, type ServerTool } from './serverTools';

type ServerView = 'servers' | 'git' | 'databases' | 'containers';

const VIEW_ICONS: Record<ServerView, LucideIcon> = {
  servers: Server,
  git: GitBranch,
  databases: Database,
  containers: Boxes,
};

export function ServersMenu() {
  const { t } = useTranslation();
  const { reduced } = useMotionPreference();
  const route = useRoute((s) => s.route);
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  // A tool that opened a dialog keeps the focus there instead of the trigger.
  const keepFocus = useRef(false);
  const active = navEntryOf(route) === 'servers';
  // As the old tabs: Contenedores, Git and Bases de datos only with something to show (or open).
  const containers = useContainersVisible();
  const git = useGitVisible();
  const databases = useDatabasesVisible();
  const views = (['servers', 'git', 'databases', 'containers'] satisfies ServerView[]).filter(
    (r) => r === 'servers' || r === route || (r === 'git' ? git : r === 'databases' ? databases : containers),
  );
  const servers = useServers().data ?? [];
  const terminalTargets = useTerminalTargets().data;
  const openPicker = useServerPicker((s) => s.open);

  const launch = (tool: ServerTool) => {
    const only = soleCandidate(toolCandidates(tool, servers, terminalTargets));
    if (only) {
      if (tool === 'files') exploreFiles(only.id);
      else openTerminal({ serverId: only.id, serverName: only.name });
    } else {
      openPicker(tool);
    }
    keepFocus.current = true;
  };

  return (
    <>
      <Menu.Root open={open} onOpenChange={setOpen} modal={false}>
        <li className="relative">
          {active && <NavIndicator />}
          <Menu.Trigger asChild>
            <button
              ref={triggerRef}
              type="button"
              aria-current={active ? 'page' : undefined}
              data-testid="nav-servers"
              className={cx(
                'relative flex h-8 items-center gap-1 rounded-sm pr-2 pl-3 text-sm font-medium transition-colors duration-150 outline-none focus-visible:outline-2 focus-visible:outline-accent',
                active || open ? 'text-fg-1' : 'text-fg-2 hover:text-fg-1',
              )}
            >
              {t('serversMenu.trigger')}
              <motion.span
                aria-hidden
                className="grid place-items-center text-fg-3"
                animate={{ rotate: open && !reduced ? 180 : 0 }}
                transition={reduced ? reducedPreset : quick}
              >
                <ChevronDown size={14} />
              </motion.span>
            </button>
          </Menu.Trigger>
        </li>
        <Menu.Portal>
          <Menu.Content
            align="start"
            sideOffset={8}
            collisionPadding={12}
            onCloseAutoFocus={(e) => {
              if (keepFocus.current) {
                keepFocus.current = false;
                e.preventDefault();
              }
            }}
            asChild
          >
            <motion.div
              initial={{ opacity: 0, y: reduced ? 0 : -4, scale: reduced ? 1 : 0.98 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              transition={reduced ? reducedPreset : quick}
              className="z-50 w-60 rounded-md border border-border-2 bg-bg-1 p-1.5 text-sm shadow-float"
            >
              {views.map((r) => (
                <ViewItem key={r} route={r} icon={VIEW_ICONS[r]} current={route === r} />
              ))}
              <Menu.Separator className="my-1 h-px bg-border-1" />
              <ToolItem icon={FolderSearch} label={t('serversMenu.items.files')} onSelect={() => launch('files')} />
              <ToolItem icon={SquareTerminal} label={t('serversMenu.items.terminal')} onSelect={() => launch('terminal')} />
            </motion.div>
          </Menu.Content>
        </Menu.Portal>
      </Menu.Root>
      <ServerPickerDialog onDismiss={() => requestAnimationFrame(() => triggerRef.current?.focus())} />
    </>
  );
}

const ITEM =
  'flex h-8 items-center gap-2.5 rounded-sm px-2 outline-none data-[highlighted]:bg-hover data-[highlighted]:text-fg-1 [&_svg]:shrink-0';

function ViewItem({ route, icon: Icon, current }: { route: ServerView; icon: LucideIcon; current: boolean }) {
  const { t } = useTranslation();
  return (
    <Menu.Item
      onSelect={() => navigate(route)}
      aria-current={current ? 'page' : undefined}
      className={cx(ITEM, current ? 'font-medium text-fg-1' : 'text-fg-2')}
    >
      <Icon size={15} aria-hidden className={current ? 'text-accent' : 'text-fg-3'} />
      <span className="flex-1">{t(`serversMenu.items.${route}`)}</span>
      {current && (
        <>
          <Check size={14} aria-hidden className="text-accent" />
          <span className="sr-only">{`(${t('serversMenu.current')})`}</span>
        </>
      )}
    </Menu.Item>
  );
}

function ToolItem({ icon: Icon, label, onSelect }: { icon: LucideIcon; label: string; onSelect: () => void }) {
  return (
    <Menu.Item onSelect={onSelect} className={cx(ITEM, 'text-fg-2')}>
      <Icon size={15} aria-hidden className="text-fg-3" />
      {label}
    </Menu.Item>
  );
}
