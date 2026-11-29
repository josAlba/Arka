/**
 * The server picker of «Explorador de ficheros…» and «Terminal…» (SDD §14.2): every server with
 * its identity; those that cannot open the tool are disabled with the reason, in text.
 */
import { ChevronRight, FolderSearch, ServerCog, SquareTerminal } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/design-system/cx';
import { Button, Dialog } from '@/design-system/primitives';
import { exploreFiles } from '@/features/files/entry';
import { useServerEditor } from '@/features/servers/store';
import { openTerminal, useTerminalTargets } from '@/features/terminal/entry';
import { useServers } from '@/lib/ipc';
import { IdentityMark } from './IdentityMark';
import { toolCandidates, useServerPicker } from './serverTools';

export function ServerPickerDialog({ onDismiss }: { onDismiss: () => void }) {
  const { t } = useTranslation();
  const { t: tFiles } = useTranslation('files');
  const { t: tTerminal } = useTranslation('terminal');
  const tool = useServerPicker((s) => s.tool);
  const close = useServerPicker((s) => s.close);
  const servers = useServers().data ?? [];
  const terminalTargets = useTerminalTargets().data;
  const openServerEditor = useServerEditor((s) => s.openCreate);
  // Keep the last tool while the dialog fades out.
  const shown = tool ?? 'files';
  const candidates = toolCandidates(shown, servers, terminalTargets);

  const pick = (serverId: string, serverName: string) => {
    close();
    if (shown === 'files') exploreFiles(serverId);
    else openTerminal({ serverId, serverName });
  };

  return (
    <Dialog
      open={tool !== null}
      onOpenChange={(o) => {
        if (!o) {
          close();
          onDismiss();
        }
      }}
      size="sm"
      icon={shown === 'files' ? <FolderSearch size={18} aria-hidden /> : <SquareTerminal size={18} aria-hidden />}
      title={t(`serversMenu.picker.${shown}.title`)}
      description={t(`serversMenu.picker.${shown}.description`)}
    >
      {candidates.length === 0 ? (
        <div className="flex flex-col items-start gap-3 py-2 text-sm text-fg-2">
          <p>{t('serversMenu.picker.empty')}</p>
          <Button
            variant="secondary"
            icon={<ServerCog size={15} />}
            onClick={() => {
              close();
              openServerEditor();
            }}
          >
            {t('serversMenu.picker.addServer')}
          </Button>
        </div>
      ) : (
        <ul aria-label={t('serversMenu.picker.list')} className="-mx-2 flex flex-col gap-0.5" data-testid="server-picker">
          {candidates.map(({ server, reason }, i) => {
            const reasonId = `server-picker-reason-${server.id}`;
            const disabled = reason !== null;
            return (
              <li key={server.id}>
                <button
                  type="button"
                  disabled={disabled}
                  aria-describedby={disabled ? reasonId : undefined}
                  onClick={() => pick(server.id, server.name)}
                  {...(i === candidates.findIndex((c) => c.reason === null) ? { 'data-autofocus': true } : {})}
                  className={cx(
                    'group flex w-full items-center gap-3 rounded-md px-2 py-2 text-left transition-colors duration-150 outline-none focus-visible:outline-2 focus-visible:outline-accent',
                    disabled ? 'cursor-not-allowed' : 'hover:bg-hover',
                  )}
                >
                  <IdentityMark identity={server.identity} accesses={server.accesses} size={28} state={disabled ? 'disabled' : undefined} />
                  <span className="min-w-0 flex-1">
                    <span className={cx('block truncate text-sm font-medium', disabled ? 'text-fg-3' : 'text-fg-1')}>{server.name}</span>
                    {disabled ? (
                      <span id={reasonId} className="block text-xs leading-snug text-fg-3">
                        {reason.ns === 'files' ? tFiles(reason.key) : tTerminal(reason.key)}
                      </span>
                    ) : (
                      <span className="num block truncate text-xs text-fg-3">{server.host}</span>
                    )}
                  </span>
                  {!disabled && <ChevronRight size={15} aria-hidden className="shrink-0 text-fg-3 opacity-0 transition-opacity duration-150 group-hover:opacity-100 group-focus-visible:opacity-100" />}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </Dialog>
  );
}
