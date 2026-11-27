/**
 * Tasks screen + task wizard (package 2B): the "create a task" flow and the
 * reference captures in docs/ui/screenshots/2x-*.png.
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function open(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto('/#/tasks');
  await expect(page.getByRole('heading', { name: 'Tareas', level: 1 })).toBeVisible();
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
}

const wizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();

test('create a complete task and copy it now', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /api-02/ }).click();
  await next(page);
  // Resource: the api_test database, all its tables.
  await w.getByRole('checkbox', { name: 'Seleccionar api_test completa' }).click();
  await expect(w.getByText(/Todas las tablas \(28\)/)).toBeVisible();
  await next(page);
  // Schedule: weekdays at the default time.
  await w.getByRole('button', { name: 'Laborables' }).click();
  await expect(w.getByText('De lunes a viernes a las 03:15')).toBeVisible();
  await next(page);
  // Retention: the basic preset.
  await w.getByRole('radio', { name: /Básico/ }).click();
  await next(page);
  // Destinos: Este Mac as the primary (2B-dest).
  await expect(w.getByTestId('step-destinations')).toBeVisible();
  await next(page);
  // Options: the suggested name is there.
  await expect(w.getByLabel('Nombre de la tarea')).toHaveValue('api_test (MySQL)');
  await next(page);
  await expect(w.getByRole('figure')).toBeVisible();
  await w.getByRole('button', { name: 'Crear y copiar ahora' }).click();
  await expect(wizard(page)).toHaveCount(0);
  const row = page.getByRole('row').filter({ hasText: 'api_test' });
  await expect(row).toBeVisible();
  await expect(row.getByRole('progressbar')).toBeVisible({ timeout: 5_000 });
});

test('a step with problems does not let you continue', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  await next(page);
  await expect(wizard(page).getByRole('alert')).toHaveText('Elige un servidor.');
});

test('captures · tasks and wizard', async ({ page }) => {
  await open(page);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-tasks-list.png` });

  await page.getByRole('radio', { name: 'Tarjetas' }).click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-tasks-cards.png` });
  await page.getByRole('radio', { name: 'Tabla' }).click();

  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/2x-wizard-1-server.png` });

  await next(page);
  await w.getByRole('checkbox', { name: 'Seleccionar shop completa', exact: true }).click();
  await w.getByRole('checkbox', { name: 'Incluir audit_log' }).click();
  await w.getByRole('checkbox', { name: 'Incluir sessions' }).click();
  await w.getByRole('button', { name: 'Copiar solo la estructura de customers' }).click();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/2x-wizard-2-resource-db.png` });

  await next(page);
  await w.getByRole('button', { name: 'domingo' }).click();
  await w.getByRole('button', { name: 'sábado' }).click();
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/2x-wizard-3-schedule.png` });

  await next(page);
  await expect(w.getByRole('radio', { name: /Recomendado/ })).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(1200);
  const timeline = w.getByRole('group', { name: /Simulación de 90 días/ });
  const box = await timeline.boundingBox();
  if (box) await page.mouse.move(box.x + box.width * 0.72, box.y + 48);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/2x-wizard-4-retention.png` });

  await w.getByRole('radio', { name: /Personalizado/ }).click();
  await w.getByRole('switch', { name: 'Activar la regla «Mantener todas las de los últimos»' }).click();
  await w.getByRole('switch', { name: 'Activar la regla «No ocupar más de»' }).click();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-wizard-4-retention-custom.png` });

  await next(page); // Destinos (2B-dest, captured in 16x-*)
  await expect(wizard(page).getByTestId('step-destinations')).toBeVisible();
  await next(page);
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/2x-wizard-5-options.png` });

  await next(page);
  await page.waitForTimeout(1800);
  await page.screenshot({ path: `${OUT}/2x-wizard-6-summary.png` });
});

test('captures · files source and edit retention', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await next(page);
  await w.getByRole('radio', { name: 'Ficheros' }).click();
  await w.getByRole('button', { name: 'Abrir var' }).click();
  await w.getByRole('button', { name: 'Abrir www' }).click();
  await w.getByRole('button', { name: 'Usar esta carpeta' }).click();
  const include = w.getByLabel('Incluir solo');
  await include.fill('shop/**');
  await include.press('Enter');
  await page.waitForTimeout(1200);
  await page.screenshot({ path: `${OUT}/2x-wizard-2-resource-files.png` });
  await w.getByRole('button', { name: 'Cerrar el asistente' }).click();
  await page.getByRole('dialog', { name: '¿Descartar los cambios?' }).getByRole('button', { name: 'Descartar' }).click();
  await expect(wizard(page)).toHaveCount(0);

  await page.getByRole('button', { name: 'Más acciones de api_prod (MariaDB)' }).click();
  await page.getByRole('menuitem', { name: 'Editar' }).click();
  const edit = page.getByRole('dialog', { name: /Editar api_prod/ });
  await edit.getByRole('button', { name: /Retención/ }).click();
  await page.waitForTimeout(1400);
  await page.screenshot({ path: `${OUT}/2x-wizard-edit-retention.png` });
});
