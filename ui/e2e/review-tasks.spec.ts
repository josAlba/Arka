/**
 * Regressions of the task wizard found in review: a double click on "Crear"
 * creates one task, and "Crear y copiar ahora" reports the copy after the
 * wizard has closed.
 */
import { expect, test, type Page } from '@playwright/test';

test.use({ locale: 'es-ES' });

const wizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();

async function fillWizard(page: Page) {
  await page.addInitScript(() => localStorage.clear());
  await page.goto('/#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /api-02/ }).click();
  await next(page);
  await w.getByRole('checkbox', { name: 'Seleccionar api_test completa' }).click();
  await next(page);
  await next(page);
  await w.getByRole('radio', { name: /Básico/ }).click();
  await next(page);
  await next(page); // Destinos (SDD §6.11): Este Mac as the primary
  await next(page);
  await expect(w.getByRole('figure')).toBeVisible();
  return w;
}

test('a double click on "Crear" creates the task once', async ({ page }) => {
  const w = await fillWizard(page);
  await w.getByRole('button', { name: 'Crear', exact: true }).dblclick();
  await expect(wizard(page)).toHaveCount(0);
  await expect(page.getByText('Tarea api_test (MySQL) creada')).toBeVisible();
  // Give a second create time to land.
  await page.waitForTimeout(1_500);
  await expect(page.getByRole('row').filter({ hasText: 'api_test' })).toHaveCount(1);
});

test('"Crear y copiar ahora" confirms the copy after the wizard closes', async ({ page }) => {
  const w = await fillWizard(page);
  await w.getByRole('button', { name: 'Crear y copiar ahora' }).click();
  await expect(wizard(page)).toHaveCount(0);
  await expect(page.getByText('Tarea api_test (MySQL) creada; copiando ahora')).toBeVisible();
});
