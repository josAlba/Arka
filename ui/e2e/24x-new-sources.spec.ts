/**
 * MongoDB, Redis and Docker volume sources (RF-56, RF-57, RF-58) against the mock backend
 * with `?newSources=1` (a server `data-01` with MongoDB, Redis through SSH, SFTP and Docker): the MongoDB and Redis fields of
 * the server wizard, the task wizard with the engine selector, the whole MongoDB instance,
 * the Redis RDB and a Docker volume with its containers paused, the guided restore of Redis
 * and the schematic with the three new resources. Captures in docs/ui/screenshots/ (24x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.setTimeout(120_000);

async function open(page: Page, hash: string) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    localStorage.clear();
    localStorage.setItem('arka.theme', 'dark');
  });
  await page.goto(`/?newSources=1${hash}`);
}

const taskWizard = (page: Page) => page.getByRole('dialog', { name: 'Nueva tarea' });

async function resourceStep(page: Page) {
  await open(page, '#/tasks');
  await expect(page.getByRole('table', { name: 'Tareas' })).toBeVisible();
  await page.getByRole('button', { name: 'Nueva tarea' }).click();
  const w = taskWizard(page);
  await w.getByRole('radio', { name: /data-01/ }).click();
  await w.getByRole('button', { name: 'Siguiente' }).click();
  return w;
}

test('server wizard · MongoDB and Redis accesses', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const wizard = page.getByRole('dialog', { name: 'Nuevo servidor' });
  const title = wizard.locator('[data-step-title]');
  await wizard.getByLabel('Alias', { exact: true }).fill('data-02');
  await wizard.getByLabel('Host', { exact: true }).fill('10.0.3.9');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await wizard.getByRole('button', { name: /^MongoDB/ }).click();
  await expect(title).toHaveText('MongoDB · Cómo llegar a la base de datos');
  await wizard.getByRole('button', { name: 'Siguiente' }).click();
  await expect(title).toHaveText('MongoDB · Usuario de la base de datos');
  await expect(wizard.getByLabel('Puerto', { exact: true })).toHaveValue('27017');
  await expect(wizard.getByLabel('Base de autenticación')).toHaveValue('admin');
  await expect(wizard.getByRole('radio', { name: 'Si está disponible' })).toHaveCount(0);
  await wizard.getByLabel('Usuario', { exact: true }).fill('backup');

  // Back to the choice: Redis, and MongoDB keeps what was typed.
  await wizard.getByRole('navigation', { name: 'Pasos del asistente' }).getByRole('button', { name: /MongoDB/ }).click();
  await wizard.getByRole('button', { name: /^Redis/ }).click();
  await expect(title).toHaveText('Redis · Cómo entra Arka');
  await expect(wizard.getByLabel('Puerto', { exact: true })).toHaveValue('6379');
  // Without an SFTP access it copies over the network; through SSH it says what is missing.
  await expect(wizard.getByRole('radio', { name: 'Por la red' })).toBeChecked();
  await expect(wizard.getByRole('note')).toContainText('redis-cli --rdb');
  await wizard.getByRole('radio', { name: 'Por SSH' }).click();
  await expect(wizard.getByRole('alert')).toContainText('Añade el acceso SFTP');
  await wizard.getByRole('radio', { name: 'Por la red' }).click();
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/24x-server-editor-mongo-redis.png` });
});

test('task wizard · MongoDB with the whole instance, Redis and a Docker volume', async ({ page }) => {
  const w = await resourceStep(page);
  // Two database engines on the server: MongoDB first.
  const engine = w.getByRole('radiogroup', { name: 'Motor' });
  await expect(engine.getByRole('radio', { name: 'MongoDB' })).toHaveAttribute('aria-checked', 'true');
  await expect(w.getByText('Toda la instancia')).toBeVisible();
  await w.getByRole('button', { name: /^shop/ }).click();
  await expect(w.getByText('orders', { exact: true })).toBeVisible();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/24x-wizard-mongo.png` });

  // Redis: the whole RDB, nothing to pick.
  await engine.getByRole('radio', { name: 'Redis' }).click();
  const rdb = w.getByTestId('redis-source');
  await expect(rdb.getByText('Todo Redis (dump.rdb)')).toBeVisible();
  await expect(rdb.getByText('db0')).toBeVisible();
  await expect(w.getByRole('button', { name: 'Siguiente' })).toBeEnabled();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/24x-wizard-redis.png` });

  // A Docker volume, its containers paused during the copy.
  await w.getByRole('radio', { name: 'Volumen Docker' }).click();
  const volumes = w.getByTestId('volume-source');
  await expect(volumes.getByTestId('volume-shop_uploads')).toBeVisible();
  await expect(volumes.getByTestId('volume-shop_uploads')).toContainText('shop-web, shop-worker');
  await volumes.getByTestId('volume-shop_uploads').click();
  await volumes.getByRole('switch', { name: 'Pausar los contenedores que lo usan durante la copia' }).click();
  await expect(volumes.getByRole('switch', { name: 'Pausar los contenedores que lo usan durante la copia' })).toBeChecked();
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${OUT}/24x-wizard-volume.png` });
  await expect(w.getByRole('button', { name: 'Siguiente' })).toBeEnabled();
});

test('restore · Redis is guided, nothing is replaced', async ({ page }) => {
  await open(page, '#/restore');
  const w = page.getByTestId('restore-wizard');
  await expect(w).toBeVisible();
  await w.getByRole('radio', { name: /data-01/ }).click();
  await w.getByRole('radio', { name: /^La base de datos redis/ }).click();
  await w.getByRole('button', { name: 'Siguiente' }).click();
  await expect(w.getByRole('slider', { name: 'Momento a restaurar' })).toBeVisible();
  await w.getByRole('button', { name: 'Siguiente' }).click();
  const note = w.getByTestId('redis-guided');
  await expect(note).toContainText('Restauración guiada');
  await expect(note).toContainText('dump.rdb.arka-restore');
  await expect(w.getByRole('radio', { name: /Reemplazar/ })).toHaveCount(0);
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/24x-restore-redis-guided.png` });
});

test('schematic · MongoDB, Redis and a Docker volume of data-01', async ({ page }) => {
  await open(page, '');
  await expect(page.getByText('data-01').first()).toBeVisible();
  await expect(page.getByText('shop_uploads').first()).toBeVisible();
  await page.waitForTimeout(2500);
  await page.screenshot({ path: `${OUT}/24x-schematic.png` });
});
