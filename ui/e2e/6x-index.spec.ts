/**
 * Version index (SDD §12.3) against the mock backend: the report of a version (tabs, lazy file
 * tree, tables, HTML export), the search of a file across versions and the comparison of two
 * versions, plus the reference captures in docs/ui/screenshots/ (prefix 6x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function openCatalog(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/#/catalog');
  await expect(page.locator('[data-version]').first()).toBeVisible();
  await page.waitForTimeout(600);
}

/** Filters the Registro to one task (chip "Tarea"), optionally to available copies only. */
async function filterTask(page: Page, task: string, availableOnly = false) {
  const bar = page.getByRole('toolbar', { name: 'Filtros' });
  await bar.getByRole('button', { name: /^Tarea/ }).click();
  await page.getByRole('menuitemcheckbox', { name: new RegExp(`^${task.replace(/[()/]/g, '\\$&')}`) }).click();
  await page.keyboard.press('Escape');
  if (availableOnly) {
    await bar.getByRole('button', { name: /^Estado/ }).click();
    await page.getByRole('menuitemcheckbox', { name: 'Disponible' }).click();
    await page.keyboard.press('Escape');
  }
  await expect(page.locator('[data-version]').filter({ hasText: task }).first()).toBeVisible();
}

/** Opens the details of an available version of a task (newest first). */
async function expandVersion(page: Page, task: string, nth = 0) {
  await filterTask(page, task);
  const row = page.locator('[data-version][data-status="available"]').filter({ hasText: task }).nth(nth);
  await row.click();
  await expect(row).toHaveAttribute('aria-expanded', 'true');
}

async function openReport(page: Page, task: string) {
  await expandVersion(page, task);
  await page.getByRole('button', { name: 'Ver informe', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: `Informe · ${task}` });
  await expect(dialog.getByTestId('report-cards')).toBeVisible();
  return dialog;
}

test('report of a files version: tabs, lazy tree and HTML export', async ({ page }) => {
  await openCatalog(page);
  const dialog = await openReport(page, '/var/www (SFTP)');
  await expect(dialog.getByRole('region', { name: 'Fases' })).toBeVisible();
  await expect(dialog.getByRole('region', { name: 'Árbol de ficheros' })).toBeVisible();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/6x-report-summary.png` });

  // Ficheros: one folder per call; permissions, owner and the SFTP hint.
  await dialog.getByRole('tab', { name: 'Ficheros' }).click();
  await dialog.getByRole('button', { name: 'Abrir shop' }).click();
  await dialog.getByRole('button', { name: 'Abrir app' }).click();
  await dialog.getByRole('button', { name: 'Abrir Http' }).click();
  await dialog.getByRole('button', { name: 'Abrir public' }).click();
  const env = dialog.locator('[data-entry="shop/.env"]');
  await expect(env).toContainText('rw-------');
  await expect(env).toContainText('www-data:www-data');
  await expect(dialog.getByTestId('no-dates-hint')).toContainText('SFTP');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/6x-report-files.png` });

  // Avisos and Log.
  await dialog.getByRole('tab', { name: /^Avisos/ }).click();
  await expect(dialog.getByRole('tabpanel')).toBeVisible();
  await dialog.getByRole('tab', { name: 'Log' }).click();
  await expect(dialog.getByTestId('run-log')).toBeVisible();

  // Exportar HTML downloads a self-contained page.
  const download = page.waitForEvent('download');
  await dialog.getByRole('button', { name: 'Exportar HTML' }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^informe-var-www-sftp-.+\.html$/);
});

test('report of a database version: sortable tables with the CREATE', async ({ page }) => {
  await openCatalog(page);
  const dialog = await openReport(page, 'shop (MySQL)');
  await dialog.getByRole('tab', { name: 'Tablas' }).click();
  const table = dialog.getByRole('table', { name: 'Tablas de la copia' });
  await expect(table.locator('[data-table]').first()).toBeVisible();
  await table.getByRole('button', { name: 'Ver CREATE TABLE de orders' }).click();
  await expect(table.getByTestId('create-sql')).toContainText('CREATE TABLE `orders`');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/6x-report-tables.png` });
  await table.getByRole('button', { name: 'Ordenar por Filas' }).click();
  await expect(table.locator('[data-table]').first()).toHaveAttribute('data-table', 'order_items');
});

test('a version from before the index shows its summary and a note', async ({ page }) => {
  await openCatalog(page);
  await filterTask(page, 'api_prod (MariaDB)', true);
  // The oldest copy kept (GFS): months old, from before the index.
  await page.getByTestId('versions-scroll').evaluate((el) => el.scrollTo(0, el.scrollHeight));
  await page.waitForTimeout(400);
  const rows = page.locator('[data-version][data-status="available"]');
  await rows.last().click();
  await page.getByRole('button', { name: 'Ver informe', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: /^Informe · api_prod/ });
  await expect(dialog).toContainText('Esta versión es anterior al índice');
  await expect(dialog.getByTestId('report-cards')).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/6x-report-no-index.png` });
});

test('search a file in every version: groups, timeline and hints', async ({ page }) => {
  await openCatalog(page);
  await page.getByRole('toolbar', { name: 'Filtros' }).getByRole('button', { name: 'Buscar fichero' }).click();
  const dialog = page.getByRole('dialog', { name: 'Buscar un fichero en todas las versiones' });
  await dialog.getByRole('searchbox', { name: 'Ruta o nombre del fichero' }).fill('config.php');
  const results = dialog.getByTestId('search-results');
  await expect(results.locator('[data-search-group]').first()).toBeVisible();
  expect(await results.locator('[data-search-group]').count()).toBeGreaterThan(3);
  const timeline = results.locator('[data-timeline="blog/wp-config.php"]');
  await expect(timeline).toContainText('cambio');
  expect(await timeline.locator('[data-changed="true"]').count()).toBeGreaterThan(1);
  await expect(results.getByTestId('without-index')).toBeVisible();
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/6x-search.png` });

  // A glob over every task hits the limit.
  await dialog.getByRole('radio', { name: 'Patrón' }).click();
  await dialog.getByRole('searchbox').fill('**/*.php');
  await expect(results.getByTestId('truncated')).toBeVisible();

  // A dot of the timeline opens the report of its version, on top.
  await dialog.getByRole('searchbox').fill('**/wp-config.php');
  await results.locator('[data-timeline="blog/wp-config.php"] [data-changed="true"]').first().click();
  await expect(page.getByRole('dialog', { name: 'Informe · /var/www (SFTP)' })).toBeVisible();
});

test('compare two versions: counters and lists', async ({ page }) => {
  await openCatalog(page);
  await expandVersion(page, '/var/www (SFTP)');
  await page.getByRole('button', { name: 'Comparar con…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Comparar versiones' });
  const select = dialog.getByRole('combobox', { name: 'Comparar con' });
  await expect(select).toBeEnabled();
  const options = await select.locator('option').evaluateAll((els) => els.map((e) => (e instanceof HTMLOptionElement ? e.value : '')));
  await select.selectOption(options[4] ?? options.at(-1) ?? '');
  const comparison = dialog.getByTestId('comparison');
  await expect(comparison.locator('[data-counter="added"]')).not.toHaveAttribute('data-value', '0');
  await expect(comparison.locator('[data-counter="modified"]')).not.toHaveAttribute('data-value', '0');
  await expect(comparison.getByTestId('diff-files').locator('[data-diff]').first()).toBeVisible();
  await page.waitForTimeout(1400);
  await page.screenshot({ path: `${OUT}/6x-compare.png` });

  await dialog.getByRole('radio', { name: /^Añadidos/ }).click();
  await expect(comparison.getByTestId('diff-files').locator('[data-diff]').first()).toHaveAttribute('data-diff', 'added');
  await expect(comparison.getByTestId('diff-files').locator('[data-diff]:not([data-diff="added"])')).toHaveCount(0);
});

test('captures · light theme', async ({ page }) => {
  await openCatalog(page, 'light');
  await openReport(page, '/var/www (SFTP)');
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/6x-report-summary-light.png` });
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.reload();
  await expect(page.locator('[data-version]').first()).toBeVisible();
  await expandVersion(page, 'shop (MySQL)', 1);
  await page.getByRole('button', { name: 'Comparar con…' }).click();
  const dialog = page.getByRole('dialog', { name: 'Comparar versiones' });
  await expect(dialog.getByTestId('diff-tables')).toBeVisible();
  await page.waitForTimeout(1400);
  await page.screenshot({ path: `${OUT}/6x-compare-db-light.png` });
});
