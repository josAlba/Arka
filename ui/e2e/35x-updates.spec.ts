/**
 * Updates of Arka against the mock backend (SDD §16.3): the notice of the top bar and of the
 * quick panel, and Ajustes → Actualizaciones (download, wait, cancel, no connection).
 * Reference captures in docs/ui/screenshots/ (prefix 35x-).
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

test('the notice opens its section (dark, and light at the minimum size)', async ({ page }) => {
  for (const [theme, size] of [
    ['dark', { width: 1440, height: 900 }],
    ['light', { width: 1100, height: 720 }],
  ] as const) {
    await open(page, '/?calm=1&update=1', theme, size);
    const pill = page.getByTestId('update-pill');
    await expect(pill).toHaveText(/Arka 0\.7\.0/);
    // Everything in the top bar fits.
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await expect(page.getByTestId('alerts-bell')).toBeInViewport({ ratio: 1 });
    await page.screenshot({ path: `${OUT}/35x-update-pill-${theme}.png`, clip: { x: 0, y: 0, width: size.width, height: 120 } });
    await pill.click();
    await expect(page.locator('#settings-updates')).toBeInViewport();
    await expect(page.getByTestId('update-status')).toContainText('Arka 0.7.0 está disponible desde el');
    await expect(page.getByRole('button', { name: 'Novedades' })).toBeVisible();
    await page.waitForTimeout(400);
    await page.screenshot({ path: `${OUT}/35x-settings-updates-${theme}.png` });
  }
});

test('downloads, waits for the copy in progress and can be cancelled', async ({ page }) => {
  await open(page, '/?update=1#/settings');
  const section = page.locator('#settings-updates');
  await section.scrollIntoViewIfNeeded();
  await section.getByRole('button', { name: 'Actualizar y reiniciar' }).click();
  await expect(section.getByRole('progressbar')).toBeVisible();
  await expect(page.getByTestId('update-status')).toContainText('Se instalará cuando terminen las copias en curso');
  await expect(page.getByTestId('update-pill')).toHaveText('Esperando a las copias');
  await section.screenshot({ path: `${OUT}/35x-updates-waiting.png` });
  await section.getByRole('button', { name: 'Cancelar' }).click();
  await expect(section.getByRole('button', { name: 'Actualizar y reiniciar' })).toBeVisible();
});

test('without connection it says so and there is no notice', async ({ page }) => {
  await open(page, '/?calm=1&update=error#/settings');
  await expect(page.getByTestId('update-error')).toContainText('Revisa la conexión a internet');
  await expect(page.getByTestId('update-pill')).toHaveCount(0);
});

test('the quick panel says it too', async ({ page }) => {
  await open(page, '/?view=tray&calm=1&update=1', 'dark', { width: 360, height: 640 });
  await expect(page.getByTestId('tray-update')).toContainText('Arka 0.7.0 disponible');
  await page.getByTestId('tray-panel').screenshot({ path: `${OUT}/35x-tray-update.png` });
  await page.getByTestId('tray-update').getByRole('button').click();
  await expect(page).toHaveURL(/#\/settings$/);
});
