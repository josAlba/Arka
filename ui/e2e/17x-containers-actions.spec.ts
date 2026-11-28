/**
 * Phase 3 of the Containers tab (RF-32, RF-33) against the mock backend: restart and stop
 * with the container name typed, the warning about the backup tasks of a database
 * container, the live logs, the 24 h / 7 d / 30 d history, "Crear tarea de copia" and the
 * actions disabled with monitoring off. Reference captures in docs/ui/screenshots/ (17x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });

async function openTab(page: Page, theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
    localStorage.setItem('arka.containers.view', 'servers');
  }, theme);
  await page.setViewportSize({ width: 1600, height: 1000 });
  await page.goto('/?showcase=1#/containers');
  await expect(page.getByTestId('containers-screen')).toBeVisible();
  await expect(page.getByTestId('container-shop-db')).toBeVisible();
  await page.waitForTimeout(2500);
}

/** Zooms the canvas toward a node (as the 9x captures do) so its containers can be clicked. */
async function zoomToward(page: Page, testId: string, ticks = 4) {
  const box = await page.getByTestId(testId).boundingBox();
  if (!box) throw new Error(testId);
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let i = 0; i < ticks; i++) {
    await page.mouse.wheel(0, -120);
    await page.waitForTimeout(60);
  }
  await page.mouse.move(8, 400);
  await page.waitForTimeout(500);
}

async function openPanel(page: Page, server: string, container: string) {
  // Zooming toward the container keeps it under the cursor (never under the toolbar).
  await expect(page.getByTestId(`container-server-${server}`)).toBeVisible();
  await zoomToward(page, `container-${container}`);
  await page.getByTestId(`container-${container}`).click();
  const panel = page.getByTestId('container-panel');
  await expect(panel).toBeVisible();
  return panel;
}

test('restart · the container name typed, then a toast and the history', async ({ page }) => {
  await openTab(page);
  const panel = await openPanel(page, 'web-01', 'shop-db');
  const actions = panel.getByTestId('container-actions');
  await expect(actions.getByRole('button', { name: 'Reiniciar' })).toBeEnabled();
  await expect(actions.getByRole('button', { name: 'Parar' })).toBeEnabled();
  await expect(actions.getByRole('button', { name: 'Arrancar' })).toHaveCount(0);
  await expect(panel.getByTestId('container-backups')).toContainText('Crear tarea de copia');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/17x-containers-actions-panel.png` });

  await actions.getByRole('button', { name: 'Reiniciar' }).click();
  const dialog = page.getByTestId('container-action-dialog');
  await expect(dialog).toContainText('shop-db');
  await expect(dialog).toContainText('web-01');
  const run = page.getByTestId('container-action-run');
  await expect(run).toBeDisabled();
  const input = page.getByLabel('Nombre del contenedor');
  await input.fill('shop');
  await expect(run).toBeDisabled();
  await input.fill('shop-db');
  await expect(run).toBeEnabled();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/17x-containers-confirm-restart.png` });
  await run.click();
  await expect(page.getByText('shop-db se ha reiniciado')).toBeVisible({ timeout: 10_000 });
  await expect(dialog).toHaveCount(0);
  await expect(panel).toContainText('reiniciado desde Arka');
});

test('create a backup task from the database container, see it in Tasks; stopping then warns', async ({ page }) => {
  await openTab(page);
  const panel = await openPanel(page, 'web-01', 'shop-db');
  await panel.getByTestId('container-create-task').click();
  const dialog = page.getByTestId('db-task-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('nunca lee las variables de entorno');
  await expect(page.getByLabel('Usuario')).toHaveValue('root');
  await expect(page.getByTestId('db-task-create')).toBeDisabled();

  // A wrong password says so; the right one lists the databases.
  await page.getByLabel('Contraseña').fill('wrong');
  await page.getByTestId('db-task-test').click();
  await expect(dialog).toContainText('El usuario o la contraseña no son correctos');
  await page.getByLabel('Contraseña').fill('s3cret');
  await page.getByTestId('db-task-test').click();
  await expect(dialog).toContainText('Conectado: 2 bases de datos');
  await expect(page.getByTestId('db-task-database')).toHaveValue('shop');
  await expect(page.getByLabel('Nombre de la tarea')).toHaveValue('shop (shop-db)');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/17x-containers-create-task.png` });
  await page.getByTestId('db-task-create').click();
  await expect(page.getByText('Tarea «shop (shop-db)» creada')).toBeVisible();
  await expect(panel.getByTestId('container-backups')).toContainText('shop (shop-db)');

  // Stopping the container warns about that task.
  await panel.getByRole('button', { name: 'Parar' }).click();
  const confirm = page.getByTestId('container-action-dialog');
  await expect(page.getByTestId('container-stop-backups')).toContainText('La tarea shop (shop-db) copia una base de datos de este contenedor');
  await page.getByLabel('Nombre del contenedor').fill('shop-db');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/17x-containers-stop-warning.png` });
  await page.getByTestId('container-action-run').click();
  await expect(page.getByText('shop-db se ha parado')).toBeVisible({ timeout: 10_000 });
  await expect(confirm).toHaveCount(0);
  await expect(panel.getByTestId('container-actions').getByRole('button', { name: 'Arrancar' })).toBeVisible();

  // The task is in Tasks, with its container.
  await page.getByRole('button', { name: 'Tareas', exact: true }).first().click();
  await expect(page.getByTestId('task-container').filter({ hasText: 'shop-db' }).first()).toBeVisible();
});

test('logs · the tail, following live, filter, timestamps and close', async ({ page }) => {
  await openTab(page);
  const panel = await openPanel(page, 'web-01', 'shop-web');
  await panel.getByRole('button', { name: 'Ver logs' }).click();
  const logs = page.getByTestId('container-logs');
  await expect(logs).toBeVisible();
  const status = page.getByTestId('container-logs-status');
  await expect(status).toHaveAttribute('data-status', 'streaming');
  await expect(status).toContainText('500 líneas');
  // Following: new lines keep arriving.
  await expect(status).toContainText(/50[2-9] líneas/, { timeout: 5_000 });
  await expect(logs.locator('[data-stream="stderr"]').first()).toBeVisible();
  await expect(logs).toContainText('Los logs no se guardan');

  await page.getByRole('switch', { name: 'Fecha y hora' }).click();
  await expect(logs).toContainText(/\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}/);
  await page.waitForTimeout(800);
  await page.screenshot({ path: `${OUT}/17x-containers-logs.png` });

  await page.getByLabel('Filtrar líneas').fill('GET /api/cart');
  await expect(status).toContainText(/\d+ de \d+/);
  await page.getByLabel('Filtrar líneas').fill('');

  // Without following, the tail ends.
  await page.getByRole('switch', { name: 'Seguir' }).click();
  await page.getByRole('radio', { name: '100', exact: true }).click();
  await expect(status).toHaveAttribute('data-status', 'finished');
  await expect(status).toContainText('100 líneas');

  await page.keyboard.press('Escape');
  await expect(logs).toHaveCount(0);
});

test('history · 24 h, 7 d and 30 d, the tooltip and the empty state', async ({ page }) => {
  await openTab(page);
  const panel = await openPanel(page, 'web-01', 'shop-db');
  const history = panel.getByTestId('container-history');
  await history.scrollIntoViewIfNeeded();
  const charts = history.locator('[data-range]');
  await expect(charts).toHaveAttribute('data-range', '24h');
  await expect(history).toContainText('un punto por minuto');
  const cpu = history.getByTestId('history-cpu').locator('canvas');
  const box = await cpu.boundingBox();
  if (!box) throw new Error('cpu chart');
  // The history has gaps (nobody watching): hover where there is a point.
  const tooltip = history.getByTestId('history-tooltip').first();
  for (const x of [0.8, 0.7, 0.6, 0.5, 0.4, 0.9, 0.3]) {
    await page.mouse.move(box.x + box.width * x, box.y + box.height / 2, { steps: 4 });
    if (await tooltip.isVisible()) break;
    await page.waitForTimeout(150);
  }
  await expect(tooltip).toBeVisible();
  await page.mouse.move(8, 400);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/17x-containers-history-24h.png` });

  await history.getByRole('radio', { name: '7 d' }).click();
  await expect(charts).toHaveAttribute('data-range', '7d');
  await expect(history).toContainText('un punto por hora');
  await history.getByRole('radio', { name: '30 d' }).click();
  await expect(charts).toHaveAttribute('data-range', '30d');

  // A stopped container has no history.
  await page.getByRole('button', { name: 'Cerrar' }).click();
  await page.getByTestId('container-image-cleanup').click();
  await expect(page.getByTestId('container-history-empty')).toContainText('Sin histórico');
});

test('history · 30 days in the light theme (a server watched always)', async ({ page }) => {
  await openTab(page, 'light');
  const panel = await openPanel(page, 'api-02', 'api-app');
  const history = panel.getByTestId('container-history');
  await history.getByRole('radio', { name: '30 d' }).click();
  await expect(history.locator('[data-range]')).toHaveAttribute('data-range', '30d');
  await history.scrollIntoViewIfNeeded();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/17x-containers-history-30d-light.png` });
});

test('monitoring off · the actions are disabled with the reason', async ({ page }) => {
  await openTab(page);
  const panel = await openPanel(page, 'nas-media', 'jellyfin');
  const actions = panel.getByTestId('container-actions');
  await expect(actions.getByTestId('container-actions-reason')).toContainText('Activa la monitorización para actuar sobre el contenedor');
  await expect(actions.getByRole('button', { name: 'Reiniciar' })).toBeDisabled();
  await expect(actions.getByRole('button', { name: 'Parar' })).toBeDisabled();
  await expect(actions.getByRole('button', { name: 'Ver logs' })).toBeDisabled();
});
