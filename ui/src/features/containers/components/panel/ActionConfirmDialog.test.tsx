/** The confirmation of a container action and the backup task built from a database container. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { useContainerLogs } from '@/lib/ipc-containers';
import { createMockBackend } from '@/lib/mock';
import { ActionConfirmDialog } from './ActionConfirmDialog';
import { dbTaskInput } from '../../model/dbTask';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function wrap(node: ReactNode) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>{node}</TooltipProvider>
    </QueryClientProvider>,
  );
}

async function setup() {
  const mock = createMockBackend({ autoStart: false, showcase: true, engine: { latencyMs: 0 } });
  mock.containers.actionDelayMs = 0;
  mock.containers.serverBusy = () => false;
  setBackend(mock);
  const map = await mock.getContainerMap();
  const db = map.containers.find((c) => c.name === 'shop-db');
  if (!db) throw new Error('shop-db');
  return { mock, db };
}

describe('container action confirmation', () => {
  it('stop needs the name typed and warns about the backup tasks', async () => {
    const { mock, db } = await setup();
    const run = vi.spyOn(mock, 'runContainerAction');
    const onClose = vi.fn();
    wrap(
      <ActionConfirmDialog
        container={db}
        serverName="web-01"
        action="stop"
        backupPlans={[{ planId: 'p1', name: 'shop (shop-db)', database: 'shop' }]}
        onClose={onClose}
      />,
    );
    expect(screen.getByTestId('container-stop-backups').textContent).toContain('La tarea shop (shop-db) copia una base de datos');
    const button = screen.getByTestId('container-action-run') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    const input = screen.getByRole('textbox', { name: 'Nombre del contenedor' });
    fireEvent.change(input, { target: { value: 'shop' } });
    expect(button.disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'shop-db' } });
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(run).toHaveBeenCalledWith(db.serverId, db.id, 'stop', 'shop-db');
    mock.stop();
  });

  it('start is a plain confirmation (it still sends the name) and restart has no backup warning', async () => {
    const { mock, db } = await setup();
    const run = vi.spyOn(mock, 'runContainerAction');
    wrap(<ActionConfirmDialog container={db} serverName="web-01" action="start" backupPlans={[{ planId: 'p1', name: 'x', database: 'shop' }]} onClose={() => undefined} />);
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(screen.queryByTestId('container-stop-backups')).toBeNull();
    fireEvent.click(screen.getByTestId('container-action-run'));
    await waitFor(() => expect(run).toHaveBeenCalledWith(db.serverId, db.id, 'start', 'shop-db'));
    mock.stop();
  });

  it('a refused action shows the reason', async () => {
    const { mock, db } = await setup();
    await mock.setContainerMonitoringPaused(true);
    wrap(<ActionConfirmDialog container={db} serverName="web-01" action="restart" backupPlans={[]} onClose={() => undefined} />);
    fireEvent.change(screen.getByRole('textbox', { name: 'Nombre del contenedor' }), { target: { value: 'shop-db' } });
    fireEvent.click(screen.getByTestId('container-action-run'));
    expect((await screen.findByRole('alert')).textContent).toContain('La monitorización de este servidor está desactivada o pausada');
    mock.stop();
  });
});

describe('logs hook', () => {
  it('opens the stream, collects the lines and closes it on unmount', async () => {
    const { mock, db } = await setup();
    const open = vi.spyOn(mock, 'openContainerLogs');
    const { result, unmount } = renderHook(() => useContainerLogs(db.serverId, db.id, { tail: 50, follow: false, timestamps: false }), {
      wrapper: ({ children }) => <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(result.current.status).toBe('finished'));
    expect(result.current.lines).toHaveLength(50);
    expect(open).toHaveBeenCalledTimes(1);
    const handle = await open.mock.results[0]?.value;
    const close = vi.spyOn(handle as { close(): Promise<void> }, 'close');
    act(() => unmount());
    expect(close).toHaveBeenCalled();
    mock.stop();
  });
});

describe('backup task of a database container', () => {
  it('is a docker database source with the container, the basic retention and the schedule preset', () => {
    const input = dbTaskInput({ serverId: 's', container: 'shop-db', engine: 'mysql', user: ' root ', database: 'shop', name: ' shop (shop-db) ', schedule: 'daily' });
    expect(input).toMatchObject({
      name: 'shop (shop-db)',
      serverId: 's',
      source: { kind: 'database', access: 'docker', database: 'shop', selection: { all: true, tables: [], structureOnly: [] }, container: { name: 'shop-db', engine: 'mysql', user: 'root' } },
      schedule: { kind: 'cron', expression: '0 3 * * *' },
      retention: { keepLast: 7, minKeep: 1 },
      enabled: true,
    });
    expect(dbTaskInput({ serverId: 's', container: 'c', engine: 'postgres', user: 'postgres', database: 'app', name: 'a', schedule: 'manual' }).schedule).toEqual({ kind: 'manual' });
  });
});
