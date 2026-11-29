/**
 * MongoDB, Redis and Docker volume sources (RF-56, RF-57, RF-58) against the mock backend
 * with `?newSources=1` (a server `data-01` with MongoDB, Redis through SSH, SFTP and Docker): the MongoDB and Redis fields of
 * the server editor, the task wizard with the engine selector, the whole MongoDB instance,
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

test('server editor · MongoDB and Redis accesses', async ({ page }) => {
  await open(page, '#/servers');
  await page.getByRole('button', { name: 'Nuevo servidor' }).click();
  const editor = page.getByRole('dialog', { name: 'Nuevo servidor' });
  await editor.getByLabel('Nombre').fill('data-02');
  await editor.getByLabel('Host').fill('10.0.3.9');
  await editor.getByRole('button', { name: /^MongoDB/ }).click();
  const mongo = editor.getByRole('region', { name: 'MongoDB' });
  await expect(mongo.getByLabel('Base de autenticación')).toHaveValue('admin');
  await expect(mongo.getByRole('radio', { name: 'Si está disponible' })).toHaveCount(0);
  await mongo.getByLabel('Usuario').fill('backup');
  await editor.getByRole('button', { name: /^Redis/ }).click();
  const redis = editor.getByRole('region', { name: 'Redis' });
  // Through SSH without an SFTP access: it says what is missing.
  await expect(redis.getByRole('alert')).toContainText('Añade el acceso SFTP');
  await redis.getByRole('radio', { name: 'Por la red' }).click();
  await expect(redis.getByRole('note')).toContainText('redis-cli --rdb');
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
