/** The dialog of a Git operation: a destructive one needs the branch typed and offers the copy. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import { OperationDialog } from './OperationDialog';
import { capabilityText, operationTarget } from '../model/text';
import i18n from '@/i18n';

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

describe('operation dialog', () => {
  it('runs a safe operation at once', async () => {
    const mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
    setBackend(mock);
    const done = vi.fn();
    wrap(<OperationDialog repoId="repo-web-01-shop" operation={{ kind: 'fetch' }} onClose={() => undefined} onDone={done} />);
    await screen.findByText('No se perderá nada.');
    fireEvent.click(screen.getByTestId('git-run'));
    await waitFor(() => expect(done).toHaveBeenCalled());
    mock.stop();
  });

  it('a reset is red, keeps the run off until the branch is typed and sends the copy choice', async () => {
    const mock = createMockBackend({ autoStart: false, engine: { latencyMs: 0 } });
    setBackend(mock);
    const run = vi.spyOn(mock, 'runGitOperation');
    const tag = (await mock.getGitGraph('repo-web-01-shop')).refs.find((r) => r.name === 'v1.1.0')?.target ?? '';
    wrap(<OperationDialog repoId="repo-web-01-shop" operation={{ kind: 'resetHard', to: tag }} onClose={() => undefined} onDone={() => undefined} />);
    const input = await screen.findByRole('textbox', { name: 'Nombre de la rama' });
    expect(screen.getByTestId('git-operation-dialog').getAttribute('data-destructive')).toBe('true');
    expect(screen.getByText('2 ficheros modificados se perderán')).toBeTruthy();
    const button = screen.getByTestId('git-run') as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'master' } });
    expect(button.disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'main' } });
    expect(button.disabled).toBe(false);
    // Turning the safety copy off warns that nothing could be recovered.
    fireEvent.click(screen.getByRole('switch', { name: 'Hacer una copia previa' }));
    expect(screen.getByText('Sin copia previa: lo que se pierda no se podrá recuperar.')).toBeTruthy();
    fireEvent.click(button);
    await waitFor(() => expect(run).toHaveBeenCalledWith('repo-web-01-shop', { kind: 'resetHard', to: tag }, 'main', false));
    mock.stop();
  });

  it('labels', () => {
    const t = i18n.getFixedT('es', 'git');
    expect(operationTarget({ kind: 'resetHard', to: 'abcdef0123456' })).toBe('abcdef0');
    expect(operationTarget({ kind: 'resetHard', to: 'origin/main' })).toBe('origin/main');
    expect(operationTarget({ kind: 'fetch' })).toBe('');
    expect(capabilityText(t, undefined, 'ftp')).toBe('Solo lectura · FTP');
    expect(capabilityText(t, undefined, 'sftp')).toBe('Sin comprobar');
    expect(capabilityText(t, { serverId: 's', access: 'sftp', canExec: false, checkedAt: '' }, 'sftp')).toContain('no ejecuta comandos');
    expect(capabilityText(t, { serverId: 's', access: 'sftp', canExec: true, gitVersion: '2.43.0', checkedAt: '' }, 'sftp')).toBe('git 2.43.0 · comandos');
  });
});
