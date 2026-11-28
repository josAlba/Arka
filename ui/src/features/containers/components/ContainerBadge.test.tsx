/** The container badge of the schematic and the monitoring switch. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useRoute } from '@/app/router';
import { useContainersUi } from '../store';
import { ContainerBadge } from './ContainerBadge';
import { MonitoringSwitch } from './MonitoringSwitch';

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

describe('container badge', () => {
  it('shows running/total from the read model and opens the tab on the server', async () => {
    const mock = createMockBackend({ autoStart: false });
    const watch = vi.spyOn(mock, 'setContainerWatch');
    setBackend(mock);
    wrap(<ContainerBadge serverId="srv-web-01" />);
    const badge = await screen.findByTestId('container-badge-web-01');
    expect(badge.textContent).toBe('3/5');
    expect(badge.getAttribute('aria-label')).toContain('1 con problemas');
    expect(watch).not.toHaveBeenCalled();
    fireEvent.click(badge);
    expect(useRoute.getState().route).toBe('containers');
    expect(useContainersUi.getState().focusServerId).toBe('srv-web-01');
    mock.stop();
  });

  it('is grey with monitoring off and absent without Docker', async () => {
    const mock = createMockBackend({ autoStart: false });
    setBackend(mock);
    const { container } = wrap(
      <>
        <ContainerBadge serverId="srv-nas-media" />
        <ContainerBadge serverId="srv-no-docker" />
      </>,
    );
    const badge = await screen.findByTestId('container-badge-nas-media');
    expect(badge.getAttribute('aria-label')).toContain('monitorización desactivada');
    await waitFor(() => expect(container.querySelectorAll('button')).toHaveLength(1));
    mock.stop();
  });

  it('the switch has three positions', () => {
    const onChange = vi.fn();
    wrap(<MonitoringSwitch value="onDemand" name="web-01" onChange={onChange} />);
    expect(screen.getByRole('radio', { name: 'Al mirar' }).getAttribute('aria-checked')).toBe('true');
    fireEvent.click(screen.getByRole('radio', { name: 'Siempre' }));
    expect(onChange).toHaveBeenCalledWith('always');
  });
});
