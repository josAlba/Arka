/**
 * SQLite sources and charts against the mock backend: the charts of a resource (SDD §9.3 `GetPlanStats`)
 * and of the Mac panel (sunburst of space and growth with its forecast, `GetStorageGrowth`),
 * and SQLite files as a source in the task wizard (ADR-007). Reference captures in
 * docs/ui/screenshots/ (prefix 26x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, path = '/', theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

async function schematic(page: Page) {
  await open(page);
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await page.waitForTimeout(1500);
}

test('the history of a resource: figures, charts, ranges and the table fallback', async ({ page }) => {
  await schematic(page);
  await page.locator('.react-flow__node[data-id="r:plan-www"]').click();
  const history = page.getByTestId('plan-stats');
  await history.scrollIntoViewIfNeeded();
  await expect(history).toBeVisible();
  await expect(history.getByText('Tasa de éxito')).toBeVisible();
  const size = page.getByTestId('plan-stats-size');
  await expect(size.getByRole('img')).toHaveAttribute('aria-label', /copias? correctas?/);
  await expect(page.getByTestId('plan-stats-duration').getByRole('img')).toHaveAttribute('aria-label', /ejecuci/);
  await history.getByRole('radio', { name: '1 año' }).click();
  await expect(history.getByRole('radio', { name: '1 año' })).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/26x-resource-history.png` });
  await size.getByRole('button', { name: 'Ver como tabla' }).click();
  await expect(size.getByRole('table')).toBeVisible();
  await expect(size.getByRole('columnheader', { name: 'Comprimido' })).toBeVisible();
});

test('the Mac panel: sunburst of space per server and task, growth and forecast', async ({ page }) => {
  await schematic(page);
  await page.locator('.react-flow__node[data-id="mac"]').click();
  const sunburst = page.getByTestId('mac-sunburst');
  await expect(sunburst).toBeVisible();
  const slices = sunburst.getByRole('listitem');
  expect(await slices.count()).toBeGreaterThan(2);
  // A slice says what it is, by keyboard too.
  await slices.first().focus();
  await expect(slices.first()).toHaveAttribute('aria-label', /\d+ %/);
  const growth = page.getByTestId('storage-growth');
  await growth.scrollIntoViewIfNeeded();
  await expect(growth.getByRole('img')).toHaveAttribute('aria-label', /Espacio usado por Arka/);
  await expect(page.getByTestId('storage-forecast')).toHaveText(/Al ritmo actual|no crece|historial suficiente|Crece unos|No queda/);
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/26x-mac-space.png` });
  await sunburst.getByRole('button', { name: 'Ver como tabla' }).click();
  await expect(sunburst.getByRole('columnheader', { name: 'Tarea' })).toBeVisible();
});

test('the charts in the light theme and with reduced motion', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page, '/', 'light');
  await expect(page.locator('.react-flow__node[data-id="mac"]')).toBeVisible();
  await page.locator('.react-flow__node[data-id="mac"]').click();
  await expect(page.getByTestId('mac-sunburst')).toBeVisible();
  await page.getByTestId('storage-growth').scrollIntoViewIfNeeded();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/26x-mac-space-light.png` });
});

const wizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();

test('a SQLite file of a server as a new task', async ({ page }) => {
  await open(page, '/#/tasks');
  await expect(page.getByRole('heading', { name: 'Tareas', level: 1 })).toBeVisible();
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await next(page);
  await w.getByRole('radio', { name: 'Fichero SQLite' }).click();
  const source = w.getByTestId('sqlite-source');
  await expect(source).toBeVisible();
  // Browse to its folder: the database is marked.
  await source.getByRole('button', { name: 'Abrir srv' }).click();
  await source.getByRole('button', { name: 'Abrir app' }).click();
  await source.getByRole('button', { name: 'Abrir data' }).click();
  await source.getByRole('button', { name: 'Usar app.db', exact: true }).click();
  await expect(w.getByTestId('sqlite-path')).toHaveValue('/srv/app/data/app.db');
  await expect(source.getByText('events')).toBeVisible();
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/26x-wizard-sqlite.png` });
  await next(page);
  await next(page);
  await next(page);
  await next(page);
  await expect(w.getByLabel('Nombre de la tarea')).toHaveValue('app.db (SQLite)');
  await next(page);
  await w.getByRole('button', { name: 'Crear y copiar ahora' }).click();
  await expect(wizard(page)).toHaveCount(0);
  // The list shows the title without the access; its actions name the whole task.
  const row = page.getByRole('row', { name: /app\.db \(SQLite\)/ });
  await expect(row).toBeVisible();
  await expect(row.getByText('app.db', { exact: true })).toBeVisible();
});
