/**
 * The transfer wizard: Escape asks before discarding a changed transfer, and confirming closes
 * it without starting anything.
 */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { USB_ID } from '@/lib/mock/destinations';
import { useDestinationsUi } from '../store';
import { TransferWizard } from './TransferWizard';

afterEach(() => {
  cleanup();
  setBackend(null);
  useDestinationsUi.setState({ wizardOpen: false, wizardVolume: null, detailId: null, transferFrom: null, recoveryOpen: false });
});

function setup() {
  const mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
  setBackend(mock);
  useDestinationsUi.setState({ transferFrom: USB_ID });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <TransferWizard />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('TransferWizard', () => {
  it('asks before discarding a changed transfer on Escape', async () => {
    setup();
    const target = await screen.findByTestId('transfer-target-dest-nas-oficina');
    fireEvent.click(target);
    fireEvent.keyDown(document, { key: 'Escape', code: 'Escape' });
    const discard = await screen.findByRole('dialog', { name: '¿Descartar los cambios?' });
    expect(useDestinationsUi.getState().transferFrom).toBe(USB_ID);
    fireEvent.click(within(discard).getByRole('button', { name: 'Descartar' }));
    await waitFor(() => expect(useDestinationsUi.getState().transferFrom).toBeNull());
  });
});
