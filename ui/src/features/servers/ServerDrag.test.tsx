/** Servidores: a card dragged across sections moves the server (SDD §14.4, issue #76). */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { ServerDto, ServerGroupDto } from '@/lib/contracts';
import type * as IpcModule from '@/lib/ipc';
import ServersScreen from './index';

const { moveServerToGroup } = vi.hoisted(() => ({ moveServerToGroup: vi.fn() }));

// The card's look is not under test: a light stand-in keeps the screen wiring fast.
vi.mock('./components/ServerCard', () => ({
  ServerCard: ({ server }: { server: ServerDto }) => <article data-server={server.id}>{server.name}</article>,
}));
vi.mock('./components/TestAccessDialog', () => ({ TestAccessDialog: () => null }));
vi.mock('./components/DeleteServerDialog', () => ({ DeleteServerDialog: () => null }));
vi.mock('@/features/daily/components/SshImportDialog', () => ({ SshImportDialog: () => null }));

// The command's hook is replaced by a spy: the test checks the drop reaches MoveServerToGroup.
vi.mock('@/lib/ipc', async (importOriginal) => {
  const actual = await importOriginal<typeof IpcModule>();
  const groups: ServerGroupDto[] = [
    {
      id: 'grp-produccion',
      name: 'Producción',
      identity: { hue: 250, source: 'accent' },
      position: 0,
      serverCount: 1,
      planCount: 0,
      enabledPlanCount: 0,
      copyingCount: 0,
      state: 'healthy',
      storedBytes: 0,
    },
    {
      id: 'grp-clientes',
      name: 'Clientes',
      identity: { hue: 30, source: 'accent' },
      position: 1,
      serverCount: 1,
      planCount: 0,
      enabledPlanCount: 0,
      copyingCount: 0,
      state: 'healthy',
      storedBytes: 0,
    },
  ];
  const servers: ServerDto[] = [
    {
      id: 'srv-web-01',
      name: 'web-01',
      host: '10.0.0.12',
      health: 'online',
      latencyMs: 4,
      accesses: ['mysql', 'sftp'],
      accessConfigs: [],
      planIds: [],
      identity: { hue: 250, source: 'accent' },
      groupId: 'grp-produccion',
    },
    {
      id: 'srv-crm-db',
      name: 'crm-db',
      host: '192.168.4.20',
      health: 'online',
      accesses: ['mysql'],
      accessConfigs: [],
      planIds: [],
      identity: { hue: 30, source: 'accent' },
      groupId: 'grp-clientes',
    },
    {
      id: 'srv-legacy',
      name: 'legacy',
      host: 'legacy.lan',
      health: 'unknown',
      accesses: [],
      accessConfigs: [],
      planIds: [],
      identity: { hue: 130, source: 'accent' },
    },
  ];
  const idle = () => ({ mutate: vi.fn(), isPending: false });
  return {
    ...actual,
    useServers: () => ({ data: servers, isPending: false, isError: false }),
    useServerGroups: () => ({ data: groups, isPending: false, isError: false }),
    useMoveServerToGroup: () => ({ mutate: moveServerToGroup, isPending: false }),
    useRunServerGroupNow: idle,
    useSetServerGroupPlansEnabled: idle,
  };
});

beforeEach(() => {
  // jsdom has no layout: the tests say which section is under the pointer.
  Object.defineProperty(document, 'elementFromPoint', { configurable: true, writable: true, value: vi.fn() });
});

afterEach(() => {
  cleanup();
  moveServerToGroup.mockReset();
});

function renderScreen() {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <ServersScreen />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

async function loaded(serverId: string, groupKey: string) {
  await waitFor(() => {
    expect(document.querySelector(`[data-server="${serverId}"]`)).not.toBeNull();
    expect(document.querySelector(`[data-drop-group="${groupKey}"]`)).not.toBeNull();
  });
  const card = document.querySelector<HTMLElement>(`[data-server="${serverId}"]`);
  const section = document.querySelector<HTMLElement>(`[data-drop-group="${groupKey}"]`);
  if (!card || !section) throw new Error('server card or group section not rendered');
  return { card, section };
}

/** Drags the card to `target` with pointer events (jsdom has no native HTML5 drag). */
function dragTo(card: HTMLElement, target: HTMLElement) {
  vi.spyOn(document, 'elementFromPoint').mockReturnValue(target);
  fireEvent.pointerDown(card, { button: 0, pointerId: 1, clientX: 20, clientY: 20 });
  fireEvent.pointerMove(window, { pointerId: 1, clientX: 320, clientY: 220 });
  fireEvent.pointerUp(window, { pointerId: 1, clientX: 320, clientY: 220 });
}

describe('servers · drag and drop between groups', () => {
  it('moves a card to another group section', async () => {
    renderScreen();
    const { card, section } = await loaded('srv-web-01', 'grp-clientes');

    vi.spyOn(document, 'elementFromPoint').mockReturnValue(section);
    fireEvent.pointerDown(card, { button: 0, pointerId: 1, clientX: 20, clientY: 20 });
    fireEvent.pointerMove(window, { pointerId: 1, clientX: 320, clientY: 220 });
    // The destination highlights and shows its label while the card is over it.
    expect(screen.getByText('Suelta para mover aquí')).toBeTruthy();
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 320, clientY: 220 });

    expect(moveServerToGroup).toHaveBeenCalledTimes(1);
    expect(moveServerToGroup).toHaveBeenCalledWith({ serverId: 'srv-web-01', groupId: 'grp-clientes' }, expect.anything());
  });

  it('moves a card to "Sin grupo"', async () => {
    renderScreen();
    const { card, section } = await loaded('srv-crm-db', 'ungrouped');
    dragTo(card, section);

    expect(moveServerToGroup).toHaveBeenCalledTimes(1);
    expect(moveServerToGroup).toHaveBeenCalledWith({ serverId: 'srv-crm-db', groupId: null }, expect.anything());
  });

  it('ignores a release in the card’s own section', async () => {
    renderScreen();
    const { card, section } = await loaded('srv-web-01', 'grp-produccion');
    dragTo(card, section);

    expect(moveServerToGroup).not.toHaveBeenCalled();
  });
});
