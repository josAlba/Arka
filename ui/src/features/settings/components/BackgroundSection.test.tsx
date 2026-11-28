/** Ajustes → Segundo plano: labels per system and a login item the system does not allow. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { TooltipProvider } from '@/design-system/primitives';
import type { SettingsDto } from '@/lib/contracts';
import { setBackend } from '@/lib/ipc';
import { createMockBackend } from '@/lib/mock';
import type { Platform } from '@/lib/platform';
import { useSaveSettings } from '../hooks/useSaveSettings';
import { backgroundKeys } from '../model/background';
import { BackgroundSection } from './BackgroundSection';

afterEach(() => {
  cleanup();
  setBackend(null);
});

function Harness({ settings, os }: { settings: SettingsDto; os: Platform }) {
  const saver = useSaveSettings();
  return <BackgroundSection settings={settings} saver={saver} os={os} />;
}

function wrap(settings: SettingsDto, os: Platform) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <TooltipProvider>
        <Harness settings={settings} os={os} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

describe('settings · background', () => {
  it('names the system the app starts with', () => {
    expect(backgroundKeys('macos').login).toBe('settings.login.macos');
    expect(backgroundKeys('windows').loginHint).toBe('settings.loginHint.windows');
    expect(backgroundKeys('linux').closeNote).toBe('settings.closeNote.linux');
    expect(backgroundKeys('other').os).toBe('macos');
  });

  it.each([
    ['macos', 'Iniciar Arka con macOS', /barra de menús/, true],
    ['windows', 'Iniciar Arka con Windows', /área de notificación \(junto al reloj\)/, false],
    ['linux', 'Iniciar Arka con Linux', /bandeja del sistema/, false],
  ] as const)('%s: label, hint and its notes', async (os, label, hint, dock) => {
    const mock = createMockBackend({ autoStart: false });
    setBackend(mock);
    wrap(await mock.getSettings(), os);
    expect(screen.getByRole('switch', { name: label })).toBeTruthy();
    expect(screen.getByText(/^Arranca al iniciar sesión/).textContent).toMatch(hint);
    expect(screen.queryByRole('radiogroup', { name: 'Mostrar Arka en el Dock' }) !== null).toBe(dock);
    expect(screen.queryByTestId('windows-pin') !== null).toBe(os === 'windows');
    mock.stop();
  });

  it('saves what opens at login and the Dock', async () => {
    const mock = createMockBackend({ autoStart: false });
    const update = vi.spyOn(mock, 'updateSettings');
    setBackend(mock);
    wrap(await mock.getSettings(), 'macos');
    fireEvent.click(screen.getByRole('radio', { name: 'Abrir la ventana' }));
    await waitFor(() => expect(update).toHaveBeenCalledWith({ openWindowAtLogin: true }));
    fireEvent.click(screen.getByRole('radio', { name: 'Siempre' }));
    await waitFor(() => expect(update).toHaveBeenCalledWith({ dockIcon: 'always' }));
    mock.stop();
  });

  it('a login item the system does not allow: the reason inline, the switch unchanged', async () => {
    const mock = createMockBackend({ autoStart: false, loginItemBlocked: true });
    setBackend(mock);
    const settings = await mock.getSettings();
    wrap(settings, 'windows');
    const toggle = screen.getByRole('switch', { name: 'Iniciar Arka con Windows' });
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    expect(toggle.hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('login-item-error').textContent).toMatch(/No se puede cambiar desde Arka: El sistema no permite/);
    mock.stop();
  });

  it('a change the plugin rejects shows why and keeps the switch', async () => {
    const mock = createMockBackend({ autoStart: false });
    setBackend({ ...mock, updateSettings: () => Promise.reject(new Error('Operation not permitted')) });
    const settings = await mock.getSettings();
    wrap(settings, 'macos');
    const toggle = screen.getByRole('switch', { name: 'Iniciar Arka con macOS' });
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    fireEvent.click(toggle);
    expect(await screen.findByTestId('login-item-error')).toBeTruthy();
    expect(screen.getByRole('switch', { name: 'Iniciar Arka con macOS' }).getAttribute('aria-checked')).toBe('true');
    mock.stop();
  });
});
