/**
 * Arka in the background against the mock backend (SDD §14.15): the quick panel as its own route
 * (`?view=tray`, the `tray-panel` window in the app), its actions and keyboard, the pause band
 * of the schematic and Ajustes → Segundo plano on macOS, Windows and a system that does not
 * allow the login item. Reference captures in docs/ui/screenshots/ (prefix 15x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES', timezoneId: 'Europe/Madrid' });
test.setTimeout(90_000);

async function open(page: Page, path: string, theme: 'dark' | 'light' = 'dark', size = { width: 1440, height: 900 }) {
  await page.setViewportSize(size);
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

const PANEL = { width: 360, height: 640 };
const panel = (page: Page) => page.getByTestId('tray-panel');

test('panel · copies in progress, alerts and next copies (dark and light)', async ({ page }) => {
  for (const theme of ['dark', 'light'] as const) {
    await open(page, '/?view=tray', theme, PANEL);
    await expect(page.getByTestId('tray-headline')).toHaveText(/^Copiando shop \(MySQL\)/);
    await expect(page.getByTestId('tray-disk')).toContainText('libres en este Mac');
    const active = page.getByTestId('tray-active');
    await expect(active.getByRole('progressbar')).toBeVisible();
    await expect(active.getByRole('button', { name: 'Cancelar shop (MySQL)' })).toBeVisible();
    const alerts = page.getByTestId('tray-alerts');
    await expect(alerts.getByRole('button', { name: /^Ver: / }).first()).toBeVisible();
    expect(await alerts.getByRole('button', { name: /^Ver: / }).count()).toBeLessThanOrEqual(3);
    await expect(page.getByTestId('tray-next').getByLabel(/, (hoy|mañana|\d+\/\d+) /).first()).toBeVisible();
    // The whole app is not loaded: no top bar, no schematic.
    await expect(page.getByRole('navigation')).toHaveCount(0);
    await page.waitForTimeout(500);
    await panel(page).screenshot({ path: `${OUT}/15x-tray-panel-${theme}.png` });
  }
});

test('panel · all good (dark and light)', async ({ page }) => {
  for (const theme of ['dark', 'light'] as const) {
    await open(page, '/?view=tray&calm=1', theme, PANEL);
    await expect(page.getByTestId('tray-headline')).toHaveText(/^Todo al día · \d+ tareas$/);
    await expect(page.getByTestId('tray-active')).toHaveCount(0);
    await expect(page.getByTestId('tray-alerts')).toHaveCount(0);
    // The document fits the 360 px window and nothing in the header is cut off (0.1.0 showed
    // "Todo al día · 3 tare…" on 2× screens).
    const fit = await page.evaluate(() => {
      const doc = document.documentElement;
      const cut = ['tray-headline', 'tray-disk'].filter((id) => {
        const el = document.querySelector<HTMLElement>(`[data-testid="${id}"]`);
        return !el || el.scrollWidth > el.clientWidth;
      });
      return { width: doc.scrollWidth, cut };
    });
    expect(fit).toEqual({ width: PANEL.width, cut: [] });
    await page.waitForTimeout(400);
    await panel(page).screenshot({ path: `${OUT}/15x-tray-panel-calm-${theme}.png` });
  }
});

test('panel · pause until resumed, resume, and keyboard', async ({ page }) => {
  await open(page, '/?view=tray&calm=1', 'dark', PANEL);
  await expect(page.getByTestId('tray-headline')).toHaveText(/^Todo al día/);
  // The actions are reachable with the keyboard.
  await page.getByRole('button', { name: 'Copiar todo ahora' }).focus();
  await page.keyboard.press('Tab');
  await expect(page.getByRole('button', { name: 'Pausar las copias programadas' })).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(page.getByRole('menuitem', { name: 'Durante 1 hora' })).toBeVisible();
  await expect(page.getByRole('menuitem', { name: 'Hasta mañana a las 08:00' })).toBeVisible();
  await page.waitForTimeout(300);
  await panel(page).screenshot({ path: `${OUT}/15x-tray-panel-pause-menu.png` });
  await page.getByRole('menuitem', { name: 'Hasta que las reanude' }).click();
  await expect(page.getByTestId('tray-headline')).toHaveText('Copias en pausa hasta que las reanudes');
  await expect(page.getByTestId('tray-headline').locator('..').locator('..').locator('[data-tone="paused"]')).toBeVisible();
  await page.getByRole('button', { name: 'Reanudar copias' }).click();
  await expect(page.getByTestId('tray-headline')).toHaveText(/^Todo al día/);
  await expect(page.getByRole('button', { name: 'Pausar las copias programadas' })).toBeVisible();
});

test('panel · "Ver todas" and "Ajustes" open the main window there', async ({ page }) => {
  await open(page, '/?view=tray', 'dark', PANEL);
  await page.getByRole('button', { name: 'Ver todas' }).click();
  await expect(page).toHaveURL(/#\/notifications$/);
  await expect(page.getByRole('heading', { name: 'Notificaciones', level: 1 })).toBeVisible();
  await open(page, '/?view=tray', 'dark', PANEL);
  await page.getByRole('button', { name: 'Ajustes' }).click();
  await expect(page).toHaveURL(/#\/settings$/);
});

test('panel · reduced motion: no spinning, still readable', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page, '/?view=tray', 'dark', PANEL);
  await expect(page.getByTestId('tray-headline')).toHaveText(/^Copiando/);
  await expect(panel(page).locator('.loop-spin')).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-motion', 'reduced');
});

test('schematic · "Copias en pausa hasta las …" band and Reanudar', async ({ page }) => {
  await open(page, '/?paused=1');
  const band = page.getByTestId('pause-band');
  await expect(band).toContainText(/Copias en pausa hasta (las|mañana a las) \d{2}:00/);
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/15x-schematic-paused.png` });
  await band.getByRole('button', { name: 'Reanudar' }).click();
  await expect(band).toHaveCount(0);
});

test('settings · Segundo plano on macOS, Windows and a managed system', async ({ page }) => {
  const section = (p: Page) => p.locator('#settings-background');
  await open(page, '/#/settings');
  await page.getByRole('button', { name: 'Segundo plano' }).click();
  await expect(section(page).getByRole('switch', { name: 'Iniciar Arka con macOS' })).toBeChecked();
  await expect(section(page)).toContainText('se queda en la barra de menús');
  await expect(section(page).getByRole('radiogroup', { name: 'Mostrar Arka en el Dock' })).toBeVisible();
  await section(page).getByRole('radio', { name: 'Abrir la ventana' }).click();
  await expect(page.getByRole('status').filter({ hasText: 'Guardado' })).toBeVisible();
  await page.waitForTimeout(400);
  await section(page).screenshot({ path: `${OUT}/15x-settings-background.png` });

  await open(page, '/?platform=windows#/settings', 'light');
  await page.getByRole('button', { name: 'Segundo plano' }).click();
  await expect(section(page).getByRole('switch', { name: 'Iniciar Arka con Windows' })).toBeVisible();
  await expect(section(page)).toContainText('área de notificación (junto al reloj)');
  await expect(section(page).getByTestId('windows-pin')).toBeVisible();
  await expect(section(page).getByRole('radiogroup', { name: 'Mostrar Arka en el Dock' })).toHaveCount(0);
  await page.waitForTimeout(400);
  await section(page).screenshot({ path: `${OUT}/15x-settings-background-windows.png` });

  await open(page, '/?platform=windows&loginItem=blocked#/settings');
  await page.getByRole('button', { name: 'Segundo plano' }).click();
  const toggle = section(page).getByRole('switch', { name: 'Iniciar Arka con Windows' });
  await expect(toggle).not.toBeChecked();
  await expect(toggle).toBeDisabled();
  await expect(section(page).getByTestId('login-item-error')).toContainText('No se puede cambiar desde Arka');
  await page.waitForTimeout(400);
  await section(page).screenshot({ path: `${OUT}/15x-settings-background-blocked.png` });
});
