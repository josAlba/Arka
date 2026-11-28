/** The quick panel against the mock backend (SDD §14.15). */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { TrayPanel } from './TrayPanel';

if (!('ResizeObserver' in window)) {
  Object.defineProperty(window, 'ResizeObserver', {
    value: class {
      observe() {}
      disconnect() {}
    },
  });
}

afterEach(() => {
  cleanup();
  setBackend(null);
});

function wrap() {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <TrayPanel />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('tray · quick panel', () => {
  it('shows the state, the copy in progress, the alerts and the next copies', async () => {
    const mock = createMockBackend({ autoStart: false });
    setBackend(mock);
    wrap();
    const panel = await screen.findByTestId('tray-panel');
    await waitFor(() => expect(within(panel).getByTestId('tray-headline').textContent).toMatch(/^Copiando shop/));
    expect(within(panel).getByTestId('tray-disk').textContent).toMatch(/libres en este Mac/);
    const active = within(panel).getByTestId('tray-active');
    expect(within(active).getByRole('progressbar')).toBeTruthy();
    expect(within(active).getByRole('button', { name: 'Cancelar shop (MySQL)' })).toBeTruthy();
    const alerts = within(panel).getByTestId('tray-alerts');
    expect(within(alerts).getAllByRole('button', { name: /^Ver: / }).length).toBeLessThanOrEqual(3);
    expect(within(panel).getByTestId('tray-next').textContent).not.toBe('');
    // Every action has a name.
    for (const name of ['Copiar todo ahora', 'Pausar las copias programadas', 'Abrir Arka', 'Ajustes', 'Ver todas']) {
      expect(screen.getByRole('button', { name })).toBeTruthy();
    }
    mock.stop();
  });

  it('pauses until resumed and resumes', async () => {
    const mock = createMockBackend({ autoStart: false });
    const pause = vi.spyOn(mock, 'pauseSchedule');
    setBackend(mock);
    wrap();
    await screen.findByTestId('tray-headline');
    await act(async () => {
      await mock.pauseSchedule(null);
    });
    expect(pause).toHaveBeenCalledWith(null);
    // The panel refetches on invalidation in the app; here, ask it again.
    cleanup();
    wrap();
    const resume = await screen.findByRole('button', { name: 'Reanudar copias' });
    expect(screen.getByText(/Copias en pausa hasta que las reanudes/)).toBeTruthy();
    const spy = vi.spyOn(mock, 'resumeSchedule');
    fireEvent.click(resume);
    await waitFor(() => expect(spy).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByTestId('tray-pause')).toBeTruthy());
    mock.stop();
  });

  it('opens the main window where each action leads', async () => {
    const mock = createMockBackend({ autoStart: false });
    const open = vi.spyOn(mock, 'openMainWindow');
    setBackend(mock);
    wrap();
    await screen.findByTestId('tray-headline');
    fireEvent.click(screen.getByRole('button', { name: 'Ver todas' }));
    fireEvent.click(screen.getByRole('button', { name: 'Ajustes' }));
    fireEvent.click(screen.getByRole('button', { name: 'Abrir Arka' }));
    const firstAlert = screen.getAllByRole('button', { name: /^Ver: / })[0];
    if (firstAlert) fireEvent.click(firstAlert);
    expect(open.mock.calls.map((c) => c[0]?.kind ?? 'main')).toEqual(['alerts', 'settings', 'main', 'alert']);
    mock.stop();
  });

  it('copies everything now and says how many', async () => {
    const mock = createMockBackend({ autoStart: false });
    setBackend(mock);
    wrap();
    await screen.findByTestId('tray-headline');
    fireEvent.click(screen.getByRole('button', { name: 'Copiar todo ahora' }));
    expect(await screen.findByRole('status')).toBeTruthy();
    mock.stop();
  });
});
