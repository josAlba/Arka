/** Server editor (register / edit + test access + TOFU), mounted once at the root. */
import { useState } from 'react';
import { useServers } from '@/lib/ipc';
import { ServerEditor } from './components/ServerEditor';
import { useServerEditor, type ServerEditorRequest } from './store';

export function ServerEditorHost() {
  const request = useServerEditor((s) => s.request);
  const close = useServerEditor((s) => s.close);
  const servers = useServers();
  // Keep the last request while the dialog plays its exit animation.
  const [last, setLast] = useState<ServerEditorRequest | null>(request);
  const [seq, setSeq] = useState(0);
  if (request && request !== last) {
    setLast(request);
    setSeq(seq + 1);
  }
  const shown = request ?? last;
  const open = request !== null;
  if (!shown) return null;
  if (shown.mode === 'edit') {
    const server = servers.data?.find((s) => s.id === shown.serverId);
    if (!server) return null;
    return <ServerEditor key={`edit-${server.id}-${seq}`} open={open} onClose={close} server={server} showAppearance={shown.appearance === true} />;
  }
  return <ServerEditor key={`create-${seq}`} open={open} onClose={close} {...(shown.onCreated ? { onCreated: shown.onCreated } : {})} />;
}
