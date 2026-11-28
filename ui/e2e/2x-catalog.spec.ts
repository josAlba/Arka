/**
 * Registro (SDD §8): protect/unprotect and delete a version, filter by a
 * heatmap day, jump from the schematic, and the reference captures.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

async function openCatalog(page: Page) {
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto('/#/catalog');
  await expect(page.locator('[data-version]').first()).toBeVisible();
  await page.waitForTimeout(900);
}

test('protect a version, then remove the protection', async ({ page }) => {
  await openCatalog(page);
  const row = page.locator('[data-version][data-status="available"]').nth(2);
  const id = await row.getAttribute('data-version');
  const target = page.locator(`[data-version="${id}"]`);
  await target.hover();
  await target.getByRole('button', { name: 'Proteger', exact: true }).click();
  await expect(target).toHaveAttribute('data-status', 'pinned');
  await target.getByRole('button', { name: 'Quitar protección' }).click();
  await expect(target).toHaveAttribute('data-status', 'available');
});

test('delete a version: confirmation, then a ghost that stays in the log', async ({ page }) => {
  await openCatalog(page);
  // Not the newest copy of its task (that one is always kept).
  const row = page.locator('[data-version][data-status="available"]').filter({ hasText: 'crm (MySQL)' }).nth(2);
  const id = await row.getAttribute('data-version');
  const target = page.locator(`[data-version="${id}"]`);
  await target.getByRole('button', { name: /^Acciones de/ }).click();
  await page.getByRole('menuitem', { name: 'Eliminar' }).click();
  const dialog = page.getByRole('dialog');
  await expect(dialog).toContainText('queda en el registro');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/2x-catalog-delete-confirm.png` });
  await dialog.getByRole('button', { name: 'Eliminar fichero' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(target).toHaveAttribute('data-status', 'deleted');
  await expect(target).toContainText('Eliminada');
});

test('clicking a heatmap day filters the log to that day', async ({ page }) => {
  await openCatalog(page);
  const cell = page.getByRole('button', { name: /correcta/ }).nth(40);
  await cell.click();
  await expect(cell).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('button', { name: 'Quitar filtro Fechas' })).toBeVisible();
  // Every listed version belongs to the picked day (a single day header).
  await expect(page.locator('[data-testid="versions-scroll"] h3')).toHaveCount(1);
  await cell.click();
  await expect(page.getByRole('button', { name: 'Quitar filtro Fechas' })).toHaveCount(0);
});

test('"Ver registro" in the schematic lands on the task, filtered', async ({ page }) => {
  await page.addInitScript(() => localStorage.clear());
  await page.goto('/');
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  await page.getByRole('complementary', { name: '/var/www' }).getByRole('button', { name: 'Ver registro' }).click();
  await expect(page.getByRole('toolbar', { name: 'Filtros' })).toContainText('/var/www (SFTP)');
  await expect(page.locator('[data-version]').first()).toContainText('/var/www');
  const tasks = await page.locator('[data-version]').evaluateAll((rows) => rows.map((r) => r.textContent ?? ''));
  expect(tasks.length).toBeGreaterThan(0);
  for (const text of tasks) expect(text).toContain('/var/www');
});

test('captures · Registro', async ({ page }) => {
  await openCatalog(page);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-catalog-versions.png` });

  // Expanded row.
  await page.locator('[data-version]').nth(1).click();
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/2x-catalog-version-expanded.png` });
  await page.locator('[data-version]').nth(1).click();

  // Filters: a task + deleted/protected.
  const bar = page.getByRole('toolbar', { name: 'Filtros' });
  await bar.getByRole('button', { name: /^Tarea/ }).click();
  await page.getByRole('menuitemcheckbox', { name: /shop \(MySQL\)/ }).click();
  await page.keyboard.press('Escape');
  await bar.getByRole('button', { name: /^Estado/ }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Eliminada' }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Protegida' }).click();
  await page.keyboard.press('Escape');
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-catalog-versions-filtered.png` });
  await bar.getByRole('button', { name: 'Quitar filtros' }).click();

  // Activity.
  await page.getByRole('tab', { name: 'Actividad' }).click();
  await expect(page.locator('[data-activity]').first()).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-catalog-activity.png` });

  // A finished run with its Gantt.
  await page.locator('button[data-activity]').filter({ hasText: 'Copia correcta de' }).first().click();
  await expect(page.getByRole('dialog')).toContainText('Fases');
  await page.waitForTimeout(1300);
  await page.screenshot({ path: `${OUT}/2x-catalog-run-detail.png` });
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);

  // A failed run (crm-db is offline).
  await page.locator('button[data-activity]').filter({ hasText: 'falló' }).first().click();
  await expect(page.getByRole('dialog')).toContainText('Por qué falló');
  await page.waitForTimeout(1300);
  await page.screenshot({ path: `${OUT}/2x-catalog-run-failed.png` });
});

test('an expanded version folds on a click outside or Escape, not on its own menu', async ({ page }) => {
  await openCatalog(page);
  const row = page.locator('[data-version][data-status="available"]').first();
  await row.click();
  await expect(row).toHaveAttribute('aria-expanded', 'true');

  // Its ⋯ menu belongs to the row: opening and closing it keeps the row open.
  await row.hover();
  await row.getByRole('button', { name: /^Acciones de / }).click();
  await expect(page.getByRole('menu')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toBeHidden();
  await expect(row).toHaveAttribute('aria-expanded', 'true');

  // A click elsewhere folds it.
  await page.getByRole('heading', { name: 'Registro' }).click();
  await expect(row).toHaveAttribute('aria-expanded', 'false');

  // Escape folds it too.
  await row.click();
  await expect(row).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(row).toHaveAttribute('aria-expanded', 'false');
});
