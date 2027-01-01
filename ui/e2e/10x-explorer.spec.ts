/**
 * Data explorer of a dump (SDD §14.13) against the mock backend (sql.js in the browser, opened
 * read-only): open it from the Registro, the dialog before opening, the conversion, the sheet
 * with filters and the inspector, the SQL with its export and the rejected writes, the
 * structure, plus the reference captures in docs/ui/screenshots/ (prefix 10x-).
 */
import { readFile } from 'node:fs/promises';
import { expect, test, type Locator, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
// Each test converts a copy with sql.js in the browser before it starts.
test.setTimeout(150_000);

async function openCatalog(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/#/catalog');
  // The first spec of a cold worker waits for the dev server to compile the app.
  await expect(page.locator('[data-version]').first()).toBeVisible({ timeout: 30_000 });
  await page.waitForTimeout(500);
}

/** "Explorar datos" in the details of the newest available copy of shop (MySQL). */
async function openPrepare(page: Page) {
  // Only the copies of shop (MySQL): the live list keeps still under the pointer.
  const bar = page.getByRole('toolbar', { name: 'Filtros' });
  await bar.getByRole('button', { name: /^Tarea/ }).click();
  await page.getByRole('menuitemcheckbox', { name: /^shop \(MySQL\)/ }).click();
  await page.keyboard.press('Escape');
  const row = page.locator('[data-version][data-status="available"]').filter({ hasText: 'shop (MySQL)' }).first();
  await row.click();
  await expect(row).toHaveAttribute('aria-expanded', 'true');
  await page.getByRole('button', { name: 'Explorar datos', exact: true }).first().click();
  const dialog = page.getByRole('dialog', { name: /^Explorar datos · shop/ });
  await expect(dialog.getByTestId('explore-cards')).toBeVisible();
  return dialog;
}

/** Explores some tables of shop as a sample and waits for the sheet. */
async function openExplorer(page: Page, tables = ['customers', 'orders', 'products']) {
  const dialog = await openPrepare(page);
  await dialog.getByRole('radio', { name: 'Elegir' }).click();
  await dialog.getByRole('button', { name: 'Ninguna' }).click();
  for (const name of tables) await dialog.getByRole('checkbox', { name, exact: true }).click();
  await dialog.getByRole('button', { name: 'Explorar', exact: true }).click();
  const win = page.getByTestId('explorer-window');
  await expect(win.getByTestId('explorer-grid')).toBeVisible({ timeout: 30_000 });
  await expect(win.getByTestId('readonly-badge')).toHaveText('Copia temporal · solo lectura · no afecta al servidor');
  return win;
}

/**
 * Shows a table and waits for its own sheet with rows: the rows are read from sql.js after the
 * click, behind the live Registro, so on a loaded runner the sheet can take seconds to replace
 * the previous table's one. Waiting on the grid named after the table (not on any grid, nor on
 * a cell text with the default timeout) is what makes the next steps act on the right rows.
 */
async function showTable(win: Locator, table: string) {
  await win.locator(`[data-explorer-table="${table}"]`).click();
  const grid = win.getByRole('grid', { name: `Filas de ${table}` });
  await expect(grid.locator('[data-row]').first()).toBeVisible({ timeout: 30_000 });
  return grid;
}

async function typeSql(page: Page, sql: string) {
  await page.locator('.cm-content').click();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Backspace');
  await page.keyboard.insertText(sql);
  // Close the autocompletion (Esc stays in the editor).
  await page.keyboard.press('Escape');
}

test('the dialog estimates the size and the conversion shows each table', async ({ page }) => {
  await openCatalog(page);
  const dialog = await openPrepare(page);
  // A sample is proposed for a big dump; the full copy weighs more.
  const sample = await dialog.getByTestId('explore-estimate').innerText();
  await dialog.getByRole('radio', { name: 'Completa' }).click();
  await expect(dialog.getByTestId('explore-estimate')).not.toHaveText(sample);
  await dialog.getByRole('radio', { name: 'Elegir' }).click();
  await dialog.getByRole('textbox', { name: 'Buscar tabla' }).fill('order');
  await expect(dialog.getByTestId('explore-tables').locator('li')).toHaveCount(2);
  await dialog.getByRole('textbox', { name: 'Buscar tabla' }).fill('');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/10x-explorer-prepare.png` });

  await dialog.getByRole('radio', { name: 'Todas (43)' }).click();
  await dialog.getByRole('button', { name: 'Explorar', exact: true }).click();
  const win = page.getByTestId('explorer-window');
  const preparing = win.getByTestId('explorer-preparing');
  await expect(preparing).toBeVisible();
  await expect(win.locator('[data-table-state="done"]').first()).toBeVisible({ timeout: 20_000 });
  await page.screenshot({ path: `${OUT}/10x-explorer-preparing.png` });
  await expect(win.getByTestId('explorer-grid')).toBeVisible({ timeout: 40_000 });

  // Closing deletes the temporary copy.
  await win.getByRole('button', { name: 'Cerrar y borrar la copia temporal' }).click();
  await expect(win).toHaveCount(0);
  await expect(page.getByText('Explorador cerrado: la copia temporal se ha borrado')).toBeVisible();
});

test('open from the Registro, sort and filter the sheet, inspect cells', async ({ page }) => {
  await openCatalog(page);
  const win = await openExplorer(page);
  await expect(win.getByTestId('explorer-tables').locator('[data-explorer-table]')).toHaveCount(3);
  await page.waitForTimeout(500);
  // The sheet must stay virtualized, even with thousands of sample rows.
  await expect(win.getByTestId('sheet-count')).toBeInViewport();
  expect(await win.locator('[data-row]').count()).toBeLessThan(100);
  await page.screenshot({ path: `${OUT}/10x-explorer-data.png` });

  // customers: city equals Madrid.
  let grid = await showTable(win, 'customers');
  await expect(grid.locator('[data-column="city"]')).toBeVisible();
  await grid.locator('[data-column="city"]').hover();
  await grid.getByRole('button', { name: 'Filtrar city' }).click();
  const bar = win.getByTestId('filter-bar');
  await bar.getByRole('combobox', { name: 'Condición' }).selectOption('equals');
  await bar.getByRole('textbox', { name: 'Valor' }).fill('Madrid');
  await expect(win.getByTestId('sheet-count')).toContainText(/de 2\.?500 filas/);
  const cityIndex = await grid.locator('[role="columnheader"]').evaluateAll((els) => els.findIndex((e) => e.getAttribute('data-column') === 'city'));
  const cities = await grid.locator(`[data-row] > :nth-child(${cityIndex + 1})`).allInnerTexts();
  expect(cities.length).toBeGreaterThan(3);
  expect(new Set(cities)).toEqual(new Set(['Madrid']));
  // Sort by balance (an exact DECIMAL, compared as a number), descending.
  await grid.getByRole('button', { name: 'Ordenar por balance' }).click();
  await grid.getByRole('button', { name: 'Ordenar por balance' }).click();
  await expect(grid.locator('[data-column="balance"]')).toHaveAttribute('aria-sort', 'descending');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/10x-explorer-filter.png` });

  // products: a photo stored as a BLOB, and JSON attributes.
  grid = await showTable(win, 'products');
  await expect(grid.getByText('Imagen ·').first()).toBeVisible();
  await grid.getByText('Imagen ·').first().dblclick();
  const inspector = win.getByTestId('cell-inspector');
  await expect(inspector.getByTestId('inspector-image')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/10x-explorer-inspector.png` });
  await inspector.getByRole('radio', { name: 'Hexadecimal' }).click();
  await expect(inspector.getByTestId('inspector-hex')).toContainText('89 50 4e 47');
  await grid.getByText(/^\{"color"/).first().click();
  await expect(inspector.getByTestId('inspector-json')).toContainText('"sizes"');
});

test('SQL: run with ⌘⏎, export CSV and a clear answer to writes', async ({ page }) => {
  await openCatalog(page);
  const win = await openExplorer(page);
  await win.getByRole('tab', { name: 'SQL' }).click();
  await typeSql(page, "SELECT city, COUNT(*) AS customers, ROUND(SUM(CAST(balance AS REAL)), 2) AS balance FROM customers WHERE city IS NOT NULL GROUP BY city ORDER BY customers DESC");
  await page.keyboard.press('ControlOrMeta+Enter');
  await expect(win.getByTestId('sql-status')).toContainText('filas');
  await expect(win.getByTestId('explorer-grid').locator('[data-row]').first()).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/10x-explorer-sql.png` });

  // Export the whole result as CSV.
  const download = page.waitForEvent('download');
  await win.getByRole('button', { name: 'Exportar' }).click();
  await page.getByRole('menuitem', { name: 'CSV' }).click();
  const file = await download;
  expect(file.suggestedFilename()).toBe('shop-consulta.csv');
  const csv = await readFile(await file.path(), 'utf8');
  expect(csv.split('\r\n')[0]).toBe('city,customers,balance');
  expect(csv.split('\r\n').filter(Boolean).length).toBeGreaterThan(5);

  // Writes are rejected: the copy is read-only.
  await win.getByRole('button', { name: 'Nueva consulta' }).click();
  await typeSql(page, 'DELETE FROM customers WHERE id = 1');
  await win.getByRole('button', { name: /^Ejecutar/ }).click();
  const ro = win.getByTestId('sql-readonly');
  await expect(ro).toContainText('Esta copia es de solo lectura');
  await expect(ro).toContainText('Para modificar datos, restaura la versión en una base de datos.');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/10x-explorer-readonly.png` });

  // The data did not change.
  await typeSql(page, 'SELECT COUNT(*) AS n FROM customers WHERE id = 1');
  await page.keyboard.press('ControlOrMeta+Enter');
  await expect(win.getByTestId('explorer-grid').locator('[data-row="0"]')).toContainText('1');
});

test('structure: original and SQLite types, keys, CREATE and objects not converted', async ({ page }) => {
  await openCatalog(page);
  const win = await openExplorer(page);
  await win.locator('[data-explorer-table="products"]').click();
  await win.getByRole('tab', { name: 'Estructura' }).click();
  const price = win.locator('[data-structure-column="price"]');
  await expect(price).toContainText('decimal(30,10)');
  await expect(price).toContainText('TEXT');
  await expect(win.locator('[data-structure-column="id"]')).toContainText('PK');
  await expect(win.getByTestId('create-original')).toContainText('CREATE TABLE `products`');
  const objects = win.getByTestId('structure-objects');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/10x-explorer-structure.png` });
  await objects.getByRole('button', { name: /v_daily_totals/ }).click();
  await expect(objects).toContainText('CREATE ALGORITHM=UNDEFINED');
});

test('captures · light theme', async ({ page }) => {
  await openCatalog(page, 'light');
  const win = await openExplorer(page);
  const grid = await showTable(win, 'orders');
  await grid.locator('[data-row="2"] [role="gridcell"]').nth(5).dblclick();
  await expect(win.getByTestId('cell-inspector')).toBeVisible();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/10x-explorer-data-light.png` });
});
