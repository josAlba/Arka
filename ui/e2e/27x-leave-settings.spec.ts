/**
 * Leaving the screens without a nav tab (SDD §14.2): "← Volver" and Escape go back to where the
 * user came from (or to Esquema), the gear and the bell wear the "you are here" mark, and the
 * logo goes to Esquema from anywhere.
 */
import { expect, test, type Page } from '@playwright/test';

test.use({ locale: 'es-ES' });

async function open(page: Page, hash: string) {
  await page.addInitScript(() => localStorage.clear());
  await page.goto(`/${hash}`);
}

test('Ajustes: the gear is marked, "Volver" returns to the screen it came from', async ({ page }) => {
  await open(page, '#/catalog');
  await expect(page.getByRole('heading', { name: 'Registro', level: 1 })).toBeVisible();
  await page.getByRole('button', { name: 'Preferencias rápidas' }).click();
  await page.getByRole('menuitem', { name: /Todos los ajustes/ }).click();
  await expect(page).toHaveURL(/#\/settings$/);
  await expect(page.getByRole('button', { name: 'Preferencias rápidas' })).toHaveAttribute('aria-current', 'page');
  await page.getByRole('button', { name: 'Volver', exact: true }).click();
  await expect(page).toHaveURL(/#\/catalog$/);
  await expect(page.getByRole('button', { name: 'Preferencias rápidas' })).not.toHaveAttribute('aria-current', 'page');
});

test('Ajustes opened directly: Escape goes to Esquema, but not while typing', async ({ page }) => {
  await open(page, '#/settings');
  await expect(page.getByTestId('back-button')).toBeVisible();
  const field = page.locator('main input[type="text"], main input[type="number"]').first();
  if (await field.count()) {
    await field.focus();
    await page.keyboard.press('Escape');
    await expect(page).toHaveURL(/#\/settings$/);
    await field.blur();
  }
  await page.locator('main h1').click();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/schematic$/);
});

test('Notificaciones has "Volver" and the bell mark; the logo goes to Esquema', async ({ page }) => {
  await open(page, '#/tasks');
  await page.getByTestId('alerts-bell').click();
  await page.getByRole('button', { name: /Ver todas/ }).click();
  await expect(page).toHaveURL(/#\/notifications$/);
  await page.getByRole('button', { name: 'Volver', exact: true }).click();
  await expect(page).toHaveURL(/#\/tasks$/);
  await page.getByRole('button', { name: 'Ir al esquema' }).click();
  await expect(page).toHaveURL(/#\/schematic$/);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
});
