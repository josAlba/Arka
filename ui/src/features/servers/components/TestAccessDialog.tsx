/** "Probar acceso" from a server card: tests every access of the server at once. */
import { PlugZap, RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog } from '@/design-system/primitives';
import type { ServerDto } from '@/lib/contracts';
import { formFromServer, lenderOf, toAccessInput } from '../model/form';
import { AccessTestPanel } from './AccessTestPanel';
import { ACCESS_ICON } from './accessIcons';

export function TestAccessDialog({ server, onClose }: { server: ServerDto | null; onClose: () => void }) {
  const { t } = useTranslation();
  const [runKey, setRunKey] = useState(1);
  const accesses = server ? formFromServer(server).accesses : [];
  return (
    <Dialog
      open={server !== null}
      onOpenChange={(o) => !o && onClose()}
      size="md"
      icon={<PlugZap size={18} />}
      title={t('servers.test.title', { name: server?.name ?? '' })}
      description={t('servers.test.description')}
      footer={
        <>
          <Button variant="ghost" icon={<RotateCcw size={14} aria-hidden />} onClick={() => setRunKey((k) => k + 1)}>
            {t('servers.test.again')}
          </Button>
          <Button variant="primary" onClick={onClose}>
            {t('common.close')}
          </Button>
        </>
      }
    >
      {server && (
        <ul className="flex flex-col gap-4">
          {accesses.map((a) => {
            const Icon = ACCESS_ICON[a.kind];
            return (
              <li key={a.kind} className="flex flex-col gap-2">
                <h3 className="flex items-center gap-2 text-sm font-semibold text-fg-1">
                  <Icon size={14} className="text-fg-3" aria-hidden />
                  {t(`access.${a.kind}`)}
                  {a.kind !== 'local' && <span className="num text-xs font-normal text-fg-3">:{a.port}</span>}
                </h3>
                <AccessTestPanel
                  serverId={server.id}
                  host={server.host}
                  serverName={server.name}
                  access={toAccessInput(a, lenderOf({ accesses }, a))}
                  kindLabel={t(`access.${a.kind}`)}
                  runKey={runKey}
                />
              </li>
            );
          })}
        </ul>
      )}
    </Dialog>
  );
}
