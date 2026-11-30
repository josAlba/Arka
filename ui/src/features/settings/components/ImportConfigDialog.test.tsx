/** "Importar…": file → password → preview with conflicts → "aplicar a todos" → result. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { useOpsDialogs } from '../store/opsDialogs';
import { ImportConfigDialog } from './ImportConfigDialog';

afterEach(() => {
  cleanup();
  setBackend(null);
  useOpsDialogs.getState().close();
});

function renderDialog() {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <ImportConfigDialog />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

async function pick(xml: string) {
  const input = screen.getByTestId('config-file');
  await act(async () => {
    fireEvent.change(input, { target: { files: [new File([xml], 'arka-config.xml', { type: 'application/xml' })] } });
  });
}

describe('ImportConfigDialog', () => {
  it('unlocks the secrets, shows the conflicts and imports them as copies', async () => {
    const mock = createMockBackend({ autoStart: false });
    setBackend(mock);
    // Every server and task of the mock already exists: they come back as conflicts.
    mock.ops.exportConfig(
      { selection: { all: false, groupIds: [], serverIds: ['srv-web-01'], planIds: ['plan-shop'], settings: false }, secrets: { mode: 'encrypt', password: 'correct horse battery' } },
      Date.now(),
    );
    const xml = (globalThis as { __arkaLastExport?: string }).__arkaLastExport ?? '';
    useOpsDialogs.getState().openImport();
    renderDialog();
    await pick(xml);
    await screen.findByText(/lleva las contraseñas cifradas/);
    fireEvent.change(screen.getByLabelText('Contraseña'), { target: { value: 'wrong pass' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Desbloquear' }));
    });
    await screen.findByText('La contraseña no es correcta.');
    fireEvent.change(screen.getByLabelText('Contraseña'), { target: { value: 'correct horse battery' } });
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Desbloquear' }));
    });
    const list = await screen.findByTestId('import-items');
    expect(within(list).getAllByText('Ya existe').length).toBeGreaterThanOrEqual(2);
    const applyAll = screen.getByRole('radiogroup', { name: 'Aplicar a todos' });
    fireEvent.click(within(applyAll).getByRole('radio', { name: 'Como copia' }));
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Importar' }));
    });
    const result = await screen.findByTestId('import-result');
    expect(within(result).getByText('Configuración importada')).toBeTruthy();
    await waitFor(async () => expect((await mock.listServers()).some((s) => s.name === 'web-01 (2)')).toBe(true));
  });

  it('explains a file from a newer Arka', async () => {
    setBackend(createMockBackend({ empty: true, autoStart: false }));
    useOpsDialogs.getState().openImport();
    renderDialog();
    await pick('<arka-config xmlns="https://github.com/josAlba/Arka/config/1" version="9"/>');
    await screen.findByText(/una versión más nueva de Arka/);
  });
});
