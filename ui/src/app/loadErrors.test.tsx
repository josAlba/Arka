/**
 * A failed read model is an error the user sees, not an endless skeleton or a
 * misleading empty state ("no servers yet", "no copies").
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, render, screen } from '@testing-library/react';
import type { ComponentType } from 'react';
import { afterEach, describe, expect, it } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { ActivityList } from '@/features/catalog/components/ActivityList';
import { RunDetailBody } from '@/features/catalog/components/RunDetail';
import { VersionsList } from '@/features/catalog/components/VersionsList';
import ServersScreen from '@/features/servers';
import SettingsScreen from '@/features/settings';
import TasksScreen from '@/features/tasks';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';

afterEach(() => {
  cleanup();
  setBackend(null);
});

const boom = () => Promise.reject(new Error('backend down'));

function renderWithFailingBackend(Screen: ComponentType) {
  setBackend({ ...createMockBackend({ autoStart: false }), listPlans: boom, listServers: boom, getSettings: boom, listVersions: boom, listActivity: boom, getRunDetail: boom });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <Screen />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('screens whose data fails to load', () => {
  it.each([
    ['Tareas', TasksScreen],
    ['Servidores', ServersScreen],
    ['Ajustes', SettingsScreen],
    ['Registro · copias', VersionsList],
    ['Registro · actividad', ActivityList],
    ['Detalle de ejecución', () => <RunDetailBody runId="run-1" />],
  ] as const)('%s shows the error and a retry', async (_, Screen) => {
    renderWithFailingBackend(Screen);
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('No se pudieron cargar los datos');
    expect(screen.getByRole('button', { name: 'Reintentar' })).toBeTruthy();
  });
});
