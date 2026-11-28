/**
 * Server detail view (SDD §14.4): a card opens it (its own controls do not), it shares its
 * sections with the schematic's server panel, a task opens the task detail, ⌘K "Ver servidor",
 * back/forward, and the reference capture.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/servers');
  await expect(page.getByTestId('server-card').first()).toBeVisible();
}

const detail = (page: Page) => page.getByTestId('server-detail');

test('a card opens the server detail; its controls keep their behaviour', async ({ page }) => {
  await open(page);
  const card = page.getByRole('article', { name: /web-01/ });
  // "Probar acceso" opens its dialog, not the detail.
  await card.getByRole('button', { name: 'Probar acceso' }).click();
  await expect(page.getByRole('dialog', { name: /Probar acceso a web-01/ })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/servers$/);
  // The ⋯ menu too.
  await card.getByRole('button', { name: /^Acciones de web-01/ }).click();
  await expect(page.getByRole('menu')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/servers$/);

  await card.locator('h2').click();
  await expect(detail(page)).toBeVisible();
  await expect(page).toHaveURL(/#\/servers\/.+/);
  await expect(detail(page).getByRole('heading', { level: 1 })).toHaveText('web-01');
  await expect(page.getByTestId('server-panel-accesses')).toBeVisible();
  for (const id of ['server-pulse', 'server-alerts', 'server-activity', 'server-containers']) await expect(page.getByTestId(id)).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/26x-server-detail.png` });

  // A task opens the task detail, and back returns here.
  await detail(page).getByRole('button', { name: /^Abrir shop/ }).click();
  await expect(page.getByTestId('task-detail')).toBeVisible();
  await page.goBack();
  await expect(detail(page)).toBeVisible();
  await page.getByRole('button', { name: 'Volver a Servidores' }).click();
  await expect(page).toHaveURL(/#\/servers$/);
});

test('keyboard and ⌘K open the server detail', async ({ page }) => {
  await open(page);
  await page.getByTestId('server-card').first().focus();
  await page.keyboard.press('Enter');
  await expect(detail(page)).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/servers$/);

  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Paleta de comandos' });
  await expect(palette).toBeVisible();
  await page.keyboard.type('ver servidor crm');
  await palette.getByRole('option', { name: /Ver servidor crm-db/ }).click();
  await expect(detail(page).getByRole('heading', { level: 1 })).toHaveText('crm-db');
});
