/**
 * Restore (SDD §14.9) against the mock backend: the main flows (database + files to a moment
 * with a safety backup, replacing a database with its name typed, overwriting files on the
 * server with their path typed, cancelling and undoing) and
 * the reference captures in docs/ui/screenshots/ (prefix 5x-).
 */
import { expect, test, type Page } from '@playwright/test';

const OUT = '../docs/ui/screenshots';

test.use({ locale: 'es-ES' });
test.describe.configure({ timeout: 120_000 });

async function open(page: Page, path = '/#/restore', theme: 'dark' | 'light' = 'dark') {
  await page.addInitScript((t) => {
    localStorage.clear();
    localStorage.setItem('arka.theme', t);
  }, theme);
  await page.goto(path);
}

async function openRestore(page: Page) {
  await open(page);
  await expect(page.getByRole('heading', { name: 'Restaurar', level: 1 })).toBeVisible();
  await expect(wizard(page)).toBeVisible();
}

const wizard = (page: Page) => page.getByTestId('restore-wizard');
const next = (page: Page) => wizard(page).getByRole('button', { name: 'Siguiente' }).click();
const job = (page: Page) => page.getByTestId('restore-job');
const restoreButton = (page: Page) => wizard(page).getByRole('button', { name: 'Restaurar', exact: true });

/** Steps 1–2: web-01 with the chosen resources, and the cursor `back` versions to the left. */
async function pickWebAndMoment(page: Page, card: RegExp, back = 0) {
  const w = wizard(page);
  await w.getByRole('radio', { name: /web-01/ }).click();
  await w.getByRole('radio', { name: card }).click();
  await next(page);
  const cursor = w.getByRole('slider', { name: 'Momento a restaurar' });
  await expect(cursor).toBeVisible();
  await cursor.focus();
  for (let i = 0; i < back; i++) await page.keyboard.press('ArrowLeft');
}

/** The Restore screen back to its top (the wizard fills the view). */
async function screenTop(page: Page) {
  await wizard(page).evaluate((el) => {
    let p = el.parentElement;
    while (p && getComputedStyle(p).overflowY !== 'auto') p = p.parentElement;
    if (p) p.scrollTop = 0;
  });
}

/** Waits until the summary validated the request with the backend. */
async function summaryReady(page: Page) {
  await expect(page.getByTestId('reverse-schematic')).toBeVisible();
  await expect(restoreButton(page)).toBeEnabled({ timeout: 10_000 });
}

test('restore database + files to a moment, with a safety backup', async ({ page }) => {
  await openRestore(page);
  await pickWebAndMoment(page, /Todo el servidor/, 2);
  // Two lanes, each with the version picked at the cursor.
  await expect(wizard(page).locator('[data-pick]')).toHaveCount(2);
  await expect(wizard(page).locator('[data-used]')).toHaveCount(2);
  await next(page);
  // Where: the defaults replace nothing (a new database, files that are skipped); here shop is
  // replaced and /var/www overwritten, and the preview counts the conflicts.
  await expect(wizard(page).getByRole('radio', { name: /Crear una BD nueva/ })).toHaveAttribute('aria-checked', 'true');
  await expect(wizard(page).getByRole('radio', { name: 'Saltar' })).toHaveAttribute('aria-checked', 'true');
  await wizard(page).getByRole('radio', { name: /Reemplazar shop/ }).click();
  await wizard(page).getByRole('radio', { name: 'Sobrescribir' }).click();
  await expect(wizard(page).getByText(/ficheros ya existen en el destino/)).toBeVisible({ timeout: 10_000 });
  await next(page);
  // Safety: the safety backup is on by default; replacing shop needs its name, overwriting
  // /var/www its path (with the number of files that exist there).
  await expect(wizard(page).getByRole('switch', { name: 'Hacer una copia del estado actual antes de restaurar' })).toBeChecked();
  await wizard(page).getByLabel('Escribe shop').fill('shop');
  await expect(wizard(page).getByText(/Se sobrescribirán [\d.]+ ficheros que ya existen en \/var\/www de web-01/)).toBeVisible();
  await next(page);
  await expect(wizard(page).getByRole('alert')).toHaveText('Escribe el nombre de la BD o la ruta para confirmar lo que se reemplaza.');
  await wizard(page).getByLabel('Escribe /var/www').fill('/var/www');
  await expect(wizard(page).getByText('Ruta correcta')).toBeVisible();
  await next(page);
  await summaryReady(page);
  await expect(restoreButton(page)).toHaveAttribute('data-destructive', 'true');
  await restoreButton(page).click();

  // Live: the job, the dock with a sub-bar per item, and the result.
  await expect(job(page)).toBeVisible();
  const dock = page.getByRole('region', { name: 'Copias en curso' });
  await expect(dock.locator('[data-restore-row]')).toBeVisible();
  await expect(dock.locator('[data-dock-item]')).toHaveCount(2);
  await expect(job(page)).toHaveAttribute('data-state', 'succeeded', { timeout: 90_000 });
  await expect(job(page).getByRole('button', { name: 'Deshacer: restaurar la copia previa' })).toBeVisible();
  await expect(job(page).locator('[data-item-state="succeeded"]')).toHaveCount(2);
});

test('replacing a database requires typing its name', async ({ page }) => {
  await openRestore(page);
  await pickWebAndMoment(page, /La base de datos/);
  await next(page);
  await expect(wizard(page).getByRole('radio', { name: /Crear una BD nueva/ })).toHaveAttribute('aria-checked', 'true');
  await wizard(page).getByRole('radio', { name: /Reemplazar shop/ }).click();
  await next(page);
  const field = wizard(page).getByLabel('Escribe shop');
  await next(page);
  await expect(wizard(page).getByRole('alert')).toHaveText('Escribe el nombre de la BD o la ruta para confirmar lo que se reemplaza.');
  await field.fill('shap');
  await expect(wizard(page).getByText('No coincide con shop')).toBeVisible();
  await field.fill('shop');
  await expect(wizard(page).getByText('Nombre correcto')).toBeVisible();
  await next(page);
  await summaryReady(page);
  await expect(restoreButton(page)).toHaveAttribute('data-destructive', 'true');
  await restoreButton(page).click();
  await expect(job(page)).toHaveAttribute('data-state', 'succeeded', { timeout: 90_000 });
  await expect(job(page).getByText('filas restauradas')).toBeVisible();
});

test('a restore can be cancelled', async ({ page }) => {
  await openRestore(page);
  await pickWebAndMoment(page, /Los ficheros/);
  await next(page);
  // To a folder of this Mac, keeping both: nothing is replaced, no safety backup.
  await wizard(page).getByRole('radio', { name: /A una carpeta de este Mac/ }).click();
  await wizard(page).getByLabel('Carpeta de este Mac').fill('/Users/ana/Desktop/Restaurado');
  await wizard(page).getByRole('radio', { name: 'Conservar ambos' }).click();
  await next(page);
  await expect(wizard(page).getByText(/no hace falta copia previa/)).toBeVisible();
  await next(page);
  await summaryReady(page);
  await expect(restoreButton(page)).not.toHaveAttribute('data-destructive', 'true');
  await restoreButton(page).click();
  await expect(job(page)).toHaveAttribute('data-state', 'running');
  await job(page).getByRole('button', { name: 'Cancelar la restauración' }).click();
  await expect(job(page)).toHaveAttribute('data-state', 'cancelled', { timeout: 10_000 });
  await expect(job(page).getByText('Restauración cancelada')).toBeVisible();
});

test('undo opens the wizard with the safety backup', async ({ page }) => {
  await openRestore(page);
  await pickWebAndMoment(page, /La base de datos/, 1);
  await next(page);
  await wizard(page).getByRole('radio', { name: /Reemplazar shop/ }).click();
  await next(page);
  await wizard(page).getByLabel('Escribe shop').fill('shop');
  await next(page);
  await summaryReady(page);
  await restoreButton(page).click();
  await expect(job(page)).toHaveAttribute('data-state', 'succeeded', { timeout: 90_000 });
  await job(page).getByRole('button', { name: 'Deshacer: restaurar la copia previa' }).click();
  // Steps 1 and 2 come done: the wizard opens on "Dónde" with the safety version pinned.
  await expect(wizard(page)).toBeVisible();
  await expect(wizard(page).getByRole('heading', { name: '¿Dónde se restaura?' })).toBeVisible();
  // Undoing goes back over the original database.
  await expect(wizard(page).getByRole('radio', { name: /Reemplazar shop/ })).toHaveAttribute('aria-checked', 'true');
  await wizard(page).getByRole('button', { name: /Cuándo/ }).click();
  await expect(wizard(page).getByText('Fijada')).toBeVisible();
  // The history lists the restore, with its safety backup.
  await expect(page.getByRole('region', { name: 'Historial' }).getByText('Con copia previa').first()).toBeVisible();
});

test('entries: a version of the registry and ⌘K open the wizard pre-filled', async ({ page }) => {
  await open(page, '/#/catalog');
  const row = page.locator('[data-version][data-status="available"]').first();
  await row.hover();
  await row.getByRole('button', { name: 'Restaurar esta versión' }).click();
  await expect(wizard(page)).toBeVisible();
  await expect(wizard(page).getByRole('heading', { name: '¿Dónde se restaura?' })).toBeVisible();
  await page.keyboard.press('Meta+k');
  await page.getByRole('option', { name: /Restaurar web-01 a un momento/ }).click();
  await expect(wizard(page).getByRole('heading', { name: '¿A qué momento?' })).toBeVisible();
  await expect(wizard(page).locator('[data-lane]')).toHaveCount(2);
});

// ---------------------------------------------------------------------------
// Captures
// ---------------------------------------------------------------------------

test('captures · wizard steps', async ({ page }) => {
  await openRestore(page);
  await wizard(page).getByRole('radio', { name: /web-01/ }).click();
  await expect(wizard(page).getByRole('radio', { name: /Todo el servidor/ })).toHaveAttribute('aria-checked', 'true');
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/5x-restore-1-what.png` });

  await next(page);
  const cursor = wizard(page).getByRole('slider', { name: 'Momento a restaurar' });
  await cursor.focus();
  for (let i = 0; i < 5; i++) await page.keyboard.press('ArrowLeft');
  await expect(wizard(page).getByRole('status').filter({ hasText: 'separadas' })).toBeVisible();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/5x-restore-2-when.png` });

  // A click on a point fixes that version in its lane only.
  await wizard(page).locator('[data-lane]').nth(1).locator('[data-point]').nth(-2).click();
  await expect(wizard(page).getByText('Fijada')).toBeVisible();
  await page.mouse.move(10, 10);
  await page.waitForTimeout(600);
  await page.screenshot({ path: `${OUT}/5x-restore-2b-when-pinned.png` });

  await next(page);
  await expect(wizard(page).getByText(/ficheros ya existen en el destino/)).toBeVisible({ timeout: 10_000 });
  await wizard(page).getByRole('radio', { name: 'Solo algunas' }).click();
  await expect(wizard(page).getByRole('checkbox', { name: 'orders' })).toBeVisible();
  for (const table of ['orders', 'order_items', 'customers']) await wizard(page).getByRole('checkbox', { name: table, exact: true }).click();
  await page.waitForTimeout(500);
  await page.screenshot({ path: `${OUT}/5x-restore-3-where-db.png` });

  const files = wizard(page).getByRole('region', { name: '/var/www' });
  await files.scrollIntoViewIfNeeded();
  await files.getByRole('button', { name: 'Abrir shop' }).click();
  await expect(files.getByRole('button', { name: 'Abrir public' })).toBeVisible();
  await files.getByRole('checkbox', { name: 'shop/storage' }).click();
  await files.getByRole('button', { name: 'Ver cuáles' }).click();
  await page.waitForTimeout(600);
  await screenTop(page);
  // Only the step scrolls: the card of the files at its top.
  await files.evaluate((el) => {
    const box = el.closest('.overflow-y-auto');
    if (box instanceof HTMLElement && el instanceof HTMLElement) box.scrollTop = el.offsetTop - 20;
  });
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/5x-restore-3b-where-files.png` });

  // Overwriting on the server: the path has to be typed in the next step.
  await files.getByRole('radio', { name: 'Sobrescribir' }).click();
  await next(page);
  await wizard(page).getByLabel('Escribe /var/www').fill('/var/ww');
  await page.waitForTimeout(400);
  await page.screenshot({ path: `${OUT}/5x-restore-4-safety.png` });
  await wizard(page).getByLabel('Escribe /var/www').fill('/var/www');

  await next(page);
  await summaryReady(page);
  await screenTop(page);
  await page.waitForTimeout(1600);
  await page.screenshot({ path: `${OUT}/5x-restore-5-summary.png` });

  await restoreButton(page).click();
  await expect(job(page).locator('[data-item-state="running"]').first()).toBeVisible({ timeout: 60_000 });
  await page.waitForTimeout(1800);
  await page.screenshot({ path: `${OUT}/5x-restore-running.png` });

  await expect(job(page)).toHaveAttribute('data-state', /succeeded|partiallySucceeded/, { timeout: 90_000 });
  await page.waitForTimeout(900);
  await page.screenshot({ path: `${OUT}/5x-restore-result.png` });
});

test('captures · schematic restoring, history and detail', async ({ page }) => {
  await page.setViewportSize({ width: 1600, height: 1000 });
  await openRestore(page);
  await pickWebAndMoment(page, /Los ficheros/);
  await next(page);
  await wizard(page).getByRole('radio', { name: 'Sobrescribir' }).click();
  await next(page);
  // Overwriting with the safety backup off: the line goes straight to "Restaurando".
  await wizard(page).getByRole('switch', { name: 'Hacer una copia del estado actual antes de restaurar' }).click();
  await wizard(page).getByLabel('Escribe /var/www').fill('/var/www');
  await next(page);
  await summaryReady(page);
  await restoreButton(page).click();
  await expect(job(page).locator('[data-item-state="running"]')).toBeVisible({ timeout: 20_000 });
  await page.getByRole('navigation', { name: 'Secciones' }).getByRole('button', { name: 'Esquema' }).click();
  await expect(page.locator('[data-line-state="restoring"]').first()).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(1200);
  // Closer to web-01: the reversed line, its badge and the halo of the resource.
  const node = await page.locator('.react-flow__node[data-id="r:plan-www"]').boundingBox();
  if (node) {
    await page.mouse.move(node.x + node.width, node.y + node.height / 2);
    for (let i = 0; i < 3; i++) {
      await page.keyboard.down('Control');
      await page.mouse.wheel(0, -100);
      await page.keyboard.up('Control');
      await page.waitForTimeout(60);
    }
    await page.mouse.move(8, 400);
  }
  await page.waitForTimeout(1800);
  await page.screenshot({ path: `${OUT}/5x-schematic-restoring.png` });

  await page.getByRole('navigation', { name: 'Secciones' }).getByRole('button', { name: 'Restaurar' }).click();
  await expect(job(page)).toHaveAttribute('data-state', /succeeded|partiallySucceeded|failed/, { timeout: 90_000 });
  await page.getByRole('button', { name: 'Nueva restauración' }).first().click();
  const history = page.getByRole('region', { name: 'Historial' });
  await history.evaluate((el) => el.scrollIntoView({ block: 'start' }));
  await page.waitForTimeout(700);
  await page.screenshot({ path: `${OUT}/5x-restore-history.png` });

  // The detail of a restore that failed partly: Gantt per item and log.
  await history.locator('[data-restore]').filter({ hasText: 'Restaurada en parte' }).first().click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.waitForTimeout(1400);
  await page.screenshot({ path: `${OUT}/5x-restore-detail.png` });
});
