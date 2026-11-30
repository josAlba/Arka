/** The server wizard (create / edit / add or change an access), mounted once at the root. */
import { AnimatePresence } from 'motion/react';
import { useState } from 'react';
import { useServers } from '@/lib/ipc';
import { useServerEditor, type ServerEditorRequest } from './store';
import { ServerWizard, type WizardStart } from './wizard/ServerWizard';

function startOf(request: ServerEditorRequest): WizardStart {
  switch (request.mode) {
    case 'create':
      return { at: 'server' };
    case 'edit':
      return { at: 'server', ...(request.appearance ? { appearance: true } : {}) };
    case 'addAccess':
      return { at: 'kind' };
    case 'editAccess':
      return { at: 'access', kind: request.kind };
  }
}

export function ServerEditorHost() {
  const request = useServerEditor((s) => s.request);
  const close = useServerEditor((s) => s.close);
  const servers = useServers();
  // Each request opens a fresh wizard (its draft starts from the request).
  const [seq, setSeq] = useState(0);
  const [last, setLast] = useState<ServerEditorRequest | null>(request);
  if (request !== last) {
    setLast(request);
    if (request) setSeq(seq + 1);
  }
  const server = request && request.mode !== 'create' ? servers.data?.find((s) => s.id === request.serverId) : undefined;
  const ready = request !== null && (request.mode === 'create' || server !== undefined);
  return (
    <AnimatePresence>
      {ready && (
        <ServerWizard
          key={seq}
          {...(server ? { server } : {})}
          start={startOf(request)}
          {...(request.mode === 'create' && request.onCreated ? { onCreated: request.onCreated } : {})}
          onClose={close}
        />
      )}
    </AnimatePresence>
  );
}
