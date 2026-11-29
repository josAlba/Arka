/**
 * The Bases de datos tab (SDD §14.2, §14.4): every database of every server with its live size,
 * its coverage ("Sin copia" + "Crear tarea"), filters and sorting; a row opens the database detail.
 * Reference captures 29x-.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page) {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/');
  // «Servidores ▾» in the top bar holds the server views (SDD §14.2).
  await page.getByRole('navigation', { name: 'Secciones' }).getByRole('button', { name: 'Servidores' }).click();
  await page.getByRole('menuitem', { name: 'Bases de datos' }).click();
  await expect(page).toHaveURL(/#\/databases$/);
  await expect(page.getByTestId('databases-table')).toBeVisible();
}

test('the table joins the live databases with their copies; a row opens the detail', async ({ page }) => {
  await open(page);
  const rows = page.getByTestId('database-row');
  const shop = rows.filter({ hasText: /^.*shop/ }).first();
  await expect(shop).toBeVisible();
  await expect(shop).not.toContainText('Sin copia');
  // Some database without a task offers to create one.
  await page.getByTestId('databases-filter-uncovered').click();
  const uncovered = rows.first();
  await expect(uncovered).toContainText('Sin copia');
  await expect(uncovered.getByRole('button', { name: 'Crear tarea' })).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/29x-databases-uncovered.png` });
  // "Crear tarea" opens the wizard (the row's own control: it does not navigate).
  await uncovered.getByRole('button', { name: 'Crear tarea' }).click();
  await expect(page.getByRole('dialog', { name: 'Nueva tarea' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page).toHaveURL(/#\/databases$/);
  await page.getByTestId('databases-filter-uncovered').click();

  // Sort by size, descending: the biggest first.
  await page.getByRole('button', { name: 'Ordenar por Tamaño' }).click();
  await page.getByRole('button', { name: 'Ordenar por Tamaño' }).click();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/29x-databases-tab.png` });

  // Enter on the shop row: the detail, with its tables and the task that copies it.
  await shop.focus();
  await page.keyboard.press('Enter');
  const detail = page.getByTestId('database-detail');
  await expect(detail).toBeVisible();
  await expect(page).toHaveURL(/#\/databases\/[^/]+\/mysql\/shop$/);
  await expect(page.getByTestId('database-plan').first()).toBeVisible();
  await expect(page.getByTestId('database-tables')).toContainText('orders');
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/29x-database-detail.png` });
  await page.getByRole('button', { name: 'Abrir tarea' }).click();
  await expect(page.getByTestId('task-detail')).toBeVisible();
  await page.goBack();
  await page.getByRole('button', { name: 'Volver a Bases de datos' }).click();
  await expect(page).toHaveURL(/#\/databases$/);
});

test('MongoDB and Redis show with their engine; «Crear tarea» opens the wizard on that engine', async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/?newSources=1#/databases');
  await expect(page.getByTestId('databases-table')).toBeVisible();
  const rows = page.getByTestId('database-row');
  await page.getByRole('button', { name: 'MongoDB' }).click();
  await expect(rows.filter({ hasText: 'Todas las bases de datos' })).toHaveCount(1);
  const analytics = rows.filter({ hasText: 'analytics' });
  await expect(analytics).toContainText('Sin copia');
  await expect(rows.filter({ hasText: /shop/ }).first()).not.toContainText('Sin copia');
  await page.getByRole('button', { name: 'MongoDB' }).click();
  await page.getByRole('button', { name: 'Redis' }).click();
  await expect(rows.filter({ hasText: 'Instancia Redis' })).toHaveCount(1);
  await page.getByRole('button', { name: 'Redis' }).click();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/29x-databases-engines.png` });

  await analytics.getByRole('button', { name: 'Crear tarea' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nueva tarea' });
  await expect(wizard).toBeVisible();
  await expect(wizard.getByRole('radio', { name: 'MongoDB' })).toHaveAttribute('aria-checked', 'true');
});
