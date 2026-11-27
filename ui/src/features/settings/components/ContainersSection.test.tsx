/** Ajustes → Monitorización de contenedores: the global pause and the mode of each server. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { ContainersSection } from './ContainersSection';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function wrap(node: React.ReactNode) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>{node}</TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('settings · container monitoring', () => {
  it('lists the servers with Docker and changes their mode', async () => {
    const mock = createMockBackend({ autoStart: false });
    const setMode = vi.spyOn(mock, 'setContainerMonitoring');
    setBackend(mock);
    wrap(<ContainersSection />);
    const row = await screen.findByTestId('monitoring-row-srv-web-01');
    expect(row.textContent).toContain('web-01');
    const modes = within(row).getByRole('radiogroup', { name: 'Modo de web-01' });
    expect(within(modes).getByRole('radio', { name: /Al mirar/ }).getAttribute('aria-checked')).toBe('true');
    fireEvent.click(within(modes).getByRole('radio', { name: /Siempre/ }));
    await waitFor(() => expect(setMode).toHaveBeenCalledWith('srv-web-01', 'always'));
    await waitFor(async () => expect((await mock.getContainerMap()).servers.find((s) => s.id === 'srv-web-01')?.monitoring).toBe('always'));
    // nas-media has its monitoring off.
    const nas = screen.getByTestId('monitoring-row-srv-nas-media');
    expect(within(nas).getByRole('radio', { name: /Desactivada/ }).getAttribute('aria-checked')).toBe('true');
    mock.stop();
  });

  it('pauses and resumes all the monitoring', async () => {
    const mock = createMockBackend({ autoStart: false });
    const pause = vi.spyOn(mock, 'setContainerMonitoringPaused');
    setBackend(mock);
    wrap(<ContainersSection />);
    await screen.findByTestId('monitoring-row-srv-web-01');
    const toggle = screen.getByRole('switch', { name: 'Pausar toda la monitorización' });
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    fireEvent.click(toggle);
    await waitFor(() => expect(pause).toHaveBeenCalledWith(true));
    await waitFor(() => expect(screen.getByRole('switch', { name: 'Pausar toda la monitorización' }).getAttribute('aria-checked')).toBe('true'));
    expect(screen.getByText(/ningún servidor se conecta a Docker/)).toBeTruthy();
    fireEvent.click(screen.getByRole('switch', { name: 'Pausar toda la monitorización' }));
    await waitFor(() => expect(pause).toHaveBeenLastCalledWith(false));
    mock.stop();
  });

  it('says so when no server has Docker', async () => {
    const mock = createMockBackend({ autoStart: false, empty: true });
    setBackend(mock);
    wrap(<ContainersSection />);
    expect(await screen.findByText('Ningún servidor tiene un acceso Docker.')).toBeTruthy();
    expect(screen.getByRole('button', { name: /Ir a Servidores/ })).toBeTruthy();
    mock.stop();
  });
});
